// SPDX-License-Identifier: LGPL-3.0-or-later
//! ICC.1 lut8Type and lut16Type, three device channels to the D50 PCS.
//! The embedded 3×3 matrix only applies to XYZ input, never device RGB.
use super::{BAD, Error, FROM_D50, Result, UNSUPPORTED, encode, short};

#[derive(Clone, Copy)]
struct Table<'a> {
    bytes: &'a [u8],
    word: bool,
}
impl Table<'_> {
    fn value(self, i: usize) -> f64 {
        if self.word {
            f64::from(u16::from_be_bytes([
                self.bytes[2 * i],
                self.bytes[2 * i + 1],
            ])) / 65535.
        } else {
            f64::from(self.bytes[i]) / 255.
        }
    }
    fn curve(self, channel: usize, length: usize, x: f64) -> f64 {
        let x = x.clamp(0., 1.) * (length - 1) as f64;
        let j = (x as usize).min(length - 2);
        let i = channel * length + j;
        let a = self.value(i);
        a + (self.value(i + 1) - a) * (x - j as f64)
    }
    // Tetrahedral interpolation, blue coordinate varies fastest.
    fn interpolate(self, n: usize, rgb: [f64; 3]) -> [f64; 3] {
        let mut index = 0;
        let mut edges = [(0., 0); 3];
        for ((edge, x), stride) in edges.iter_mut().zip(rgb).zip([n * n, n, 1]) {
            let p = x.clamp(0., 1.) * (n - 1) as f64;
            let i = (p as usize).min(n - 2);
            index += i * stride;
            *edge = (p - i as f64, stride);
        }
        edges.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
        let [(x, i), (y, j), (z, k)] = edges;
        std::array::from_fn(|c| {
            let sample = |a| self.value(3 * (index + a) + c);
            sample(0) * (1. - x)
                + sample(i) * (x - y)
                + sample(i + j) * (y - z)
                + sample(i + j + k) * z
        })
    }
}

fn lab_xyz([l, a, b]: [f64; 3]) -> [f64; 3] {
    let f = |v: f64| {
        if v > 6. / 29. {
            v * v * v
        } else {
            (116. * v - 16.) * 27. / 24389.
        }
    };
    let y = (100. * l + 16.) / 116.;
    [
        0.9642 * f(y + (255. * a - 128.) / 500.),
        f(y),
        0.8249 * f(y - (255. * b - 128.) / 200.),
    ]
}

pub(super) fn convert(tag: &[u8], lab: bool, rgba: &mut [u8]) -> Result<()> {
    let (offset, input, output, word) = match tag.get(..4) {
        Some(b"mft1") => (48, 256, 256, false),
        Some(b"mft2") => (52, short(tag, 48)? as usize, short(tag, 50)? as usize, true),
        _ => return Err(UNSUPPORTED),
    };
    if tag.len() < offset || tag[4..8] != [0; 4] || tag[11] != 0 {
        return Err(BAD);
    }
    if tag[8..10] != [3, 3] {
        return Err(UNSUPPORTED);
    }
    let n = tag[10] as usize;
    if n > 65 {
        return Err(Error::Limit);
    }
    if n < 2 || !(2..=4096).contains(&input) || !(2..=4096).contains(&output) {
        return Err(BAD);
    }
    // All products below are bounded by the grid, channel and curve limits.
    let step = if word { 6 } else { 3 };
    let len = offset + step * (input + n * n * n + output);
    if tag.len() < len || tag.len() > len.next_multiple_of(4) {
        return Err(BAD);
    }
    let (curves, rest) = tag[offset..len].split_at(step * input);
    let (clut, post) = rest.split_at(step * n * n * n);
    let tables = |bytes| Table { bytes, word };
    let inputs: [[f64; 256]; 3] = std::array::from_fn(|i| {
        std::array::from_fn(|j| tables(curves).curve(i, input, j as f64 / 255.))
    });
    let out = encode();
    for p in rgba.chunks_exact_mut(4) {
        let device = std::array::from_fn(|i| inputs[i][p[i] as usize]);
        let mapped = tables(clut).interpolate(n, device);
        let pcs = std::array::from_fn(|i| tables(post).curve(i, output, mapped[i]));
        let [x, y, z] = if lab {
            // Legacy 16-bit Lab in lut16Type uses 0xff00 as white.
            lab_xyz(if word {
                pcs.map(|v| v * 65535. / 65280.)
            } else {
                pcs
            })
        } else {
            pcs.map(|v| v * if word { 65535. / 32768. } else { 255. / 128. })
        };
        for (dst, m) in p.iter_mut().zip(FROM_D50) {
            let v = m[0] * x + m[1] * y + m[2] * z;
            *dst = out[(v.clamp(0., 1.) * 65535. + 0.5) as usize];
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn grid_interpolates_all_axis_orders_and_endpoints() {
        let bytes: Vec<_> = (0..8)
            .flat_map(|i| [4, 2, 1].map(|j| if i & j == 0 { 0 } else { 255 }))
            .collect();
        let grid = Table {
            bytes: &bytes,
            word: false,
        };
        for r in [0., 0.1, 0.5, 1.] {
            for g in [0., 0.3, 0.5, 1.] {
                for b in [0., 0.5, 0.7, 1.] {
                    let rgb = [r, g, b];
                    for (x, y) in grid.interpolate(2, rgb).into_iter().zip(rgb) {
                        assert!((x - y).abs() < 1e-12);
                    }
                }
            }
        }
    }
    #[test]
    fn reject_incomplete_or_oversized_grid_before_conversion() {
        let mut buf = vec![0; 52 + 6 * (2 + 8 + 2)];
        buf[..4].copy_from_slice(b"mft2");
        buf[8..11].copy_from_slice(&[3, 3, 2]);
        buf[49] = 2;
        buf[51] = 2;
        let mut rgba = [255; 4];
        for end in 0..buf.len() {
            assert!(convert(&buf[..end], false, &mut rgba).is_err());
        }
        buf[10] = 66;
        assert_eq!(convert(&buf, false, &mut rgba), Err(Error::Limit));
        assert_eq!(rgba, [255; 4]);
        buf[10] = 2;
        convert(&buf, false, &mut rgba).unwrap();
        assert_eq!(rgba, [0, 0, 0, 255]);
    }
}
