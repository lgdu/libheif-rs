// SPDX-License-Identifier: LGPL-3.0-or-later
//! Matrix/TRC input transforms. Validate the directory before following
//! offsets. ICC allows exact tag sharing but not partial overlap.
use super::{Result, Unsupported};
mod lut;
mod render;
pub use lut::IccLut;
pub use render::decode_icc_bt2020_with_threads;

fn word(b: &[u8]) -> usize {
    u32::from_be_bytes(b[..4].try_into().unwrap()) as usize
}
fn short(b: &[u8]) -> u16 {
    u16::from_be_bytes([b[0], b[1]])
}
pub(super) fn fixed(b: &[u8]) -> f64 {
    f64::from(i32::from_be_bytes(b[..4].try_into().unwrap())) / 65536.
}

struct Profile<'a> {
    tags: std::collections::BTreeMap<[u8; 4], &'a [u8]>,
}
impl<'a> Profile<'a> {
    fn parse(data: &'a [u8]) -> Option<Self> {
        if data.len() < 132
            || word(data) != data.len()
            || &data[36..40] != b"acsp"
            || &data[16..20] != b"RGB "
        {
            return None;
        }
        let count = word(&data[128..]);
        if count > 1024 || count > (data.len() - 132) / 12 {
            return None;
        }
        let mut tags = std::collections::BTreeMap::new();
        let mut ranges = Vec::with_capacity(count);
        for entry in data[132..].chunks_exact(12).take(count) {
            let start = word(&entry[4..]);
            let len = word(&entry[8..]);
            let end = start.checked_add(len)?;
            if start < 132 + count * 12 || start % 4 != 0 || len < 8 {
                return None;
            }
            let tag = data.get(start..end)?;
            if tags.insert(entry[..4].try_into().ok()?, tag).is_some() {
                return None;
            }
            ranges.push((start, end));
        }
        ranges.sort_unstable();
        if ranges.windows(2).any(|p| p[0] != p[1] && p[0].1 > p[1].0) {
            return None;
        }
        Some(Self { tags })
    }

    fn curves(&self) -> Option<[&'a [u8]; 3]> {
        if self.tags.keys().any(|k| {
            matches!(
                k,
                b"A2B0" | b"A2B1" | b"A2B2" | b"D2B0" | b"D2B1" | b"D2B2" | b"D2B3"
            )
        }) {
            return None;
        }
        Some([
            self.tags.get(b"rTRC")?,
            self.tags.get(b"gTRC")?,
            self.tags.get(b"bTRC")?,
        ])
    }
}

// Apple Display P3 uses the canonical sRGB curve up to fixed-point
// rounding. Keep its existing transfer and fast paths.
pub(super) fn srgb_curves(profile: &[u8]) -> bool {
    let Some(curves) = Profile::parse(profile).and_then(|p| p.curves()) else {
        return false;
    };
    curves.into_iter().all(|tag| {
        let compatible = match tag.len() {
            32 => short(&tag[8..]) == 3,
            40 => short(&tag[8..]) == 4 && tag[32..] == [0; 8],
            _ => false,
        };
        compatible
            && &tag[..8] == b"para\0\0\0\0"
            && tag[10..12] == [0, 0]
            && tag[12..]
                .chunks_exact(4)
                .zip([2.4, 1. / 1.055, 0.055 / 1.055, 1. / 12.92, 0.04045])
                .all(|(v, x)| (fixed(v) - x).abs() <= 1. / 65536.)
    })
}

/// Identify the base transfer used for ISO rendering. Returns 2 for
/// custom ICC curves or unspecified signalling. This label does not
/// validate the profile, the YCbCr matrix or the coded payload.
pub fn base_transfer(grid: &heif_core::Grid<'_>) -> u16 {
    transfer(grid.color, grid.icc_profile)
}

pub(super) fn transfer(color: Option<heif_core::Nclx>, icc: Option<&[u8]>) -> u16 {
    match icc {
        Some(p) if srgb_curves(p) => 13,
        Some(_) => 2,
        None => color.map_or(2, |c| c.transfer),
    }
}

fn curve(tag: &[u8], levels: usize) -> Option<Vec<f64>> {
    if tag.len() < 12 || tag[4..8] != [0; 4] {
        return None;
    }
    let codes = (0..levels).map(|i| i as f64 / (levels - 1) as f64);
    let values: Vec<f64> = match &tag[..4] {
        b"curv" => {
            let n = word(&tag[8..]);
            if n > 65536 || tag.len() != 12 + 2 * n {
                return None;
            }
            let k = |i| f64::from(short(&tag[12 + 2 * i..]));
            match n {
                0 => codes.collect(),
                1 if k(0) > 0. => codes.map(|x| x.powf(k(0) / 256.)).collect(),
                1 => return None,
                _ => {
                    if (1..n).any(|i| k(i) < k(i - 1)) {
                        return None;
                    }
                    codes
                        .map(|x| {
                            let pos = x * (n - 1) as f64;
                            let i = (pos as usize).min(n - 2);
                            (k(i) + (k(i + 1) - k(i)) * (pos - i as f64)) / 65535.
                        })
                        .collect()
                }
            }
        }
        b"para" => {
            let kind = short(&tag[8..]) as usize;
            let n = *[1, 3, 4, 5, 7].get(kind)?;
            if tag[10..12] != [0; 2] || tag.len() != 12 + 4 * n {
                return None;
            }
            let mut params = [1., 1., 0., 0., 0., 0., 0.];
            for (out, b) in params.iter_mut().zip(tag[12..].chunks_exact(4)) {
                *out = fixed(b);
            }
            let [g, a, b, c, d, e, f] = params;
            if g <= 0.
                || a <= 0.
                || (kind >= 3 && (!(0. ..=1.).contains(&d) || c < 0. || a * d + b < 0.))
            {
                return None;
            }
            codes
                .map(|x| match kind {
                    0 => x.powf(g),
                    1 | 2 => (a * x + b).max(0.).powf(g) + c,
                    _ if x >= d => (a * x + b).powf(g) + e,
                    _ => c * x + f,
                })
                .collect()
        }
        _ => return None,
    };
    // Allow the rounding error of the fixed-point parameters at white.
    if values.iter().any(|x| !(-0.0001..=1.0001).contains(x))
        || values.windows(2).any(|v| v[0] > v[1])
    {
        return None;
    }
    Some(values.into_iter().map(|x| x.clamp(0., 1.)).collect())
}

pub(super) fn tables(profile: &[u8], depth: u8) -> Result<[Vec<f64>; 3]> {
    let err = Unsupported("ICC tone reproduction curves");
    let tags = Profile::parse(profile)
        .and_then(|p| p.curves())
        .ok_or(err)?;
    let [r, g, b] = tags.map(|tag| curve(tag, 1usize << depth));
    Ok([r.ok_or(err)?, g.ok_or(err)?, b.ok_or(err)?])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parametric_functions_and_invalid_knots() {
        for (kind, args) in [
            (0, vec![2.]),
            (1, vec![2., 1., -0.25]),
            (2, vec![2., 1., -0.25, 0.125]),
            (3, vec![2., 1., 0., 0.25, 0.25]),
            (4, vec![2., 0.5, 0., 0.0625, 0.25, 0.125, 0.125]),
        ] {
            let mut tag = b"para\0\0\0\0\0\0\0\0".to_vec();
            tag[9] = kind;
            for value in args {
                tag.extend(((value * 65536.) as i32).to_be_bytes());
            }
            let v = curve(&tag, 1024).unwrap();
            for (i, actual) in v.iter().enumerate() {
                let x = i as f64 / 1023.;
                let y = match kind {
                    0 => x * x,
                    1 | 2 => (x - 0.25).max(0.).powi(2) + if kind == 2 { 0.125 } else { 0. },
                    3 => x.max(0.25) * x,
                    _ => 0.25 * x.max(0.25) * x + 0.125,
                };
                assert!((y - actual).abs() < 1e-12);
            }
            tag.pop();
            assert!(curve(&tag, 256).is_none());
        }
        for data in [
            b"curv\0\0\0\0\0\0\0\x01\0\0".as_slice(),
            b"curv\0\0\0\0\0\0\0\x02\xff\xff\0\0",
            b"curv\0\0\0\0\xff\xff\xff\xff",
        ] {
            assert!(curve(data, 256).is_none());
        }
    }
}
