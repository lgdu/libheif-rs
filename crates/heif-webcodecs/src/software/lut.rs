// SPDX-License-Identifier: LGPL-3.0-or-later
//! ICC.1 lut8Type, lut16Type and lutAToBType, three device channels to the D50 PCS.
//! The embedded 3×3 matrix only applies to XYZ input, never device RGB.
use super::{BAD, Error, FROM_D50, Result, Transfer, UNSUPPORTED, encode, fixed, short, word};

#[path = "mpet.rs"]
pub(super) mod mpet;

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
    fn interpolate(self, dims: [usize; 3], rgb: [f64; 3]) -> [f64; 3] {
        interpolate(dims, rgb, |i| self.value(i))
    }
}

// Tetrahedral interpolation, blue coordinate varies fastest.
fn interpolate(dims: [usize; 3], rgb: [f64; 3], read: impl Fn(usize) -> f64) -> [f64; 3] {
    let mut index = 0;
    let mut edges = [(0., 0); 3];
    let [_, ny, nz] = dims;
    for (((edge, x), n), stride) in edges.iter_mut().zip(rgb).zip(dims).zip([ny * nz, nz, 1]) {
        let p = x.clamp(0., 1.) * (n - 1) as f64;
        let i = (p as usize).min(n - 2);
        index += i * stride;
        *edge = (p - i as f64, stride);
    }
    edges.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
    let [(x, i), (y, j), (z, k)] = edges;
    std::array::from_fn(|c| {
        let sample = |a| read(3 * (index + a) + c);
        sample(0) * (1. - x) + sample(i) * (x - y) + sample(i + j) * (y - z) + sample(i + j + k) * z
    })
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
        Some(b"mAB ") => return mab(tag, lab, rgba),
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
        let mapped = tables(clut).interpolate([n; 3], device);
        let pcs = std::array::from_fn(|i| tables(post).curve(i, output, mapped[i]));
        // Legacy 16-bit Lab in lut16Type uses 0xff00 as white.
        let scale = match (lab, word) {
            (true, true) => 65535. / 65280.,
            (true, false) => 1.,
            (false, true) => 65535. / 32768.,
            (false, false) => 255. / 128.,
        };
        display(p, pcs.map(|v| v * scale), lab, out);
    }
    Ok(())
}

fn display(p: &mut [u8], pcs: [f64; 3], lab: bool, out: &[u8; 65536]) {
    let [x, y, z] = if lab { lab_xyz(pcs) } else { pcs };
    for (dst, m) in p.iter_mut().zip(FROM_D50) {
        let v = m[0] * x + m[1] * y + m[2] * z;
        *dst = out[(v.clamp(0., 1.) * 65535. + 0.5) as usize];
    }
}

fn curves(mut segment: &[u8]) -> Result<[Transfer<'_>; 3]> {
    let mut curves = [const { Transfer::Identity }; 3];
    for curve in &mut curves {
        let (transfer, len) = Transfer::parse(segment)?;
        *curve = transfer;
        segment = segment.get(len.next_multiple_of(4)..).ok_or(BAD)?;
    }
    Ok(curves)
}

fn grid(data: &[u8]) -> Result<(Table<'_>, [usize; 3])> {
    if data.len() < 20 || data[3..16] != [0; 13] || data[17..20] != [0; 3] {
        return Err(BAD);
    }
    let dims = std::array::from_fn(|i| data[i] as usize);
    if dims.iter().any(|&n| n > 65) {
        return Err(Error::Limit);
    }
    let precision = data[16] as usize;
    if dims.iter().any(|&n| n < 2) || !matches!(precision, 1 | 2) {
        return Err(BAD);
    }
    let len = 3 * precision * dims.iter().product::<usize>();
    let bytes = data.get(20..20 + len).ok_or(BAD)?;
    Ok((
        Table {
            bytes,
            word: precision == 2,
        },
        dims,
    ))
}

// ICC.1 lutAToBType: [A → CLUT] → [M → affine] → B. Stage offsets
// are relative to the tag and need not follow processing order.
fn mab(tag: &[u8], lab: bool, rgba: &mut [u8]) -> Result<()> {
    if tag.len() < 32 || tag[4..8] != [0; 4] || tag[10..12] != [0; 2] {
        return Err(BAD);
    }
    if tag[8..10] != [3, 3] {
        return Err(UNSUPPORTED);
    }
    let mut offsets = [0; 5];
    for (i, offset) in offsets.iter_mut().enumerate() {
        *offset = word(tag, 12 + 4 * i)? as usize;
        if *offset != 0 && (!(32..tag.len()).contains(offset) || *offset % 4 != 0) {
            return Err(BAD);
        }
    }
    let [b, matrix, m, clut, a] = offsets;
    if b == 0 || (matrix == 0) != (m == 0) || (clut == 0) != (a == 0) {
        return Err(BAD);
    }
    // Channels can share a curve set. A matrix or CLUT cannot also
    // serve as another stage with a different element type.
    if [matrix, clut]
        .into_iter()
        .any(|pos| pos != 0 && offsets.iter().filter(|&&i| i == pos).count() != 1)
    {
        return Err(BAD);
    }
    let segment = |pos| {
        let end = offsets
            .into_iter()
            .filter(|&i| i > pos)
            .min()
            .unwrap_or(tag.len());
        &tag[pos..end]
    };
    let output = curves(segment(b))?;
    let stage1 = if a == 0 {
        None
    } else {
        let pre = curves(segment(a))?;
        let inputs: [[f64; 256]; 3] =
            std::array::from_fn(|c| std::array::from_fn(|i| pre[c].value(i as f64 / 255.)));
        Some((inputs, grid(segment(clut))?))
    };
    let stage2 = if m == 0 {
        None
    } else {
        let mut coeff = [0.; 12];
        for (i, v) in coeff.iter_mut().enumerate() {
            *v = fixed(segment(matrix), 4 * i)?;
        }
        Some((curves(segment(m))?, coeff))
    };
    let out = encode();
    for p in rgba.chunks_exact_mut(4) {
        let mut v = match &stage1 {
            None => std::array::from_fn(|i| f64::from(p[i]) / 255.),
            Some((inputs, (table, dims))) => {
                table.interpolate(*dims, std::array::from_fn(|i| inputs[i][p[i] as usize]))
            }
        };
        if let Some((middle, coeff)) = &stage2 {
            let [x, y, z] = std::array::from_fn(|i| middle[i].value(v[i]));
            v = std::array::from_fn(|i| {
                coeff[3 * i] * x + coeff[3 * i + 1] * y + coeff[3 * i + 2] * z + coeff[9 + i]
            });
        }
        let scale = if lab { 1. } else { 65535. / 32768. };
        let pcs = std::array::from_fn(|i| output[i].value(v[i]).clamp(0., 1.) * scale);
        display(p, pcs, lab, out);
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
                    for (x, y) in grid.interpolate([2; 3], rgb).into_iter().zip(rgb) {
                        assert!((x - y).abs() < 1e-12);
                    }
                }
            }
        }
    }
    #[test]
    fn mab_requires_complete_paired_stages_and_bounded_offsets() {
        let mut tag = vec![0; 32];
        tag[..4].copy_from_slice(b"mAB ");
        tag[8..10].copy_from_slice(&[3, 3]);
        tag[15] = 32;
        for _ in 0..3 {
            tag.extend_from_slice(b"curv\0\0\0\0\0\0\0\0");
        }
        let mut rgba = [0, 0, 0, 77];
        for end in 0..tag.len() {
            assert!(convert(&tag[..end], false, &mut rgba).is_err());
        }
        convert(&tag, false, &mut rgba).unwrap();
        assert_eq!(rgba, [0, 0, 0, 77]);
        for (pos, value) in [
            (12, 0),
            (12, 33),
            (12, u32::MAX),
            (16, 32),
            (20, 32),
            (24, 32),
            (28, 32),
        ] {
            let mut broken = tag.clone();
            broken[pos..pos + 4].copy_from_slice(&value.to_be_bytes());
            assert!(convert(&broken, false, &mut rgba).is_err());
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
