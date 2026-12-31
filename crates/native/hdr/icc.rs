// SPDX-License-Identifier: LGPL-3.0-or-later
//! Gray and RGB ICC input and output transforms. Validate the directory before following
//! offsets. ICC allows exact tag sharing but not partial overlap.
use super::{Result, Unsupported};
mod device;
mod gray;
mod lut;
mod mpe;
mod pipeline;
mod render;
mod target;
pub use device::IccSource;
pub use gray::IccGray;
pub use lut::{IccDeviceLink, IccLut};
pub use render::{decode_icc_bt2020_with_intent, decode_icc_bt2020_with_threads};
pub use target::IccTarget;

/// ICC table selector. A matching multi-process D2B/B2D table takes
/// precedence in its direction. Absolute colorimetric uses slot 3 for
/// these tables, whose XYZ values already include media-white adaptation.
/// The default selects the perceptual table. If an RGB
/// profile uses LUTs the requested table must exist in that direction.
/// Matrix/TRC profiles have one colorimetric transform for all intents.
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub enum IccIntent {
    /// A2B0 or B2A0, including any perceptual gamut mapping in the profile.
    #[default]
    Perceptual,
    /// A2B1 or B2A1, relative to the media white.
    RelativeColorimetric,
    /// A2B2 or B2A2.
    Saturation,
    /// A2B1 or B2A1 with ICC media-white scaling at full adaptation.
    /// Requires a positive XYZ white point. No black point compensation.
    AbsoluteColorimetric,
}

impl IccIntent {
    fn reference_black(self) -> bool {
        matches!(self, Self::Perceptual | Self::Saturation)
    }

    fn input(self) -> &'static [u8; 4] {
        match self {
            Self::Perceptual => b"A2B0",
            Self::RelativeColorimetric | Self::AbsoluteColorimetric => b"A2B1",
            Self::Saturation => b"A2B2",
        }
    }

    fn output(self) -> &'static [u8; 4] {
        match self {
            Self::Perceptual => b"B2A0",
            Self::RelativeColorimetric | Self::AbsoluteColorimetric => b"B2A1",
            Self::Saturation => b"B2A2",
        }
    }
}

fn word(b: &[u8]) -> usize {
    u32::from_be_bytes(b[..4].try_into().unwrap()) as usize
}
fn short(b: &[u8]) -> u16 {
    u16::from_be_bytes([b[0], b[1]])
}
pub(super) fn fixed(b: &[u8]) -> f64 {
    f64::from(i32::from_be_bytes(b[..4].try_into().unwrap())) / 65536.
}

use heif_core::RgbIccProfile as Profile;

pub(super) fn has_input(p: &Profile<'_>) -> bool {
    p.tags().keys().any(|k| {
        matches!(
            k,
            b"A2B0" | b"A2B1" | b"A2B2" | b"D2B0" | b"D2B1" | b"D2B2" | b"D2B3"
        )
    })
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

// A premultiplied overlay can land between any two integer codes after
// division by alpha. Evaluate ICC knots and piecewise thresholds at that
// position rather than interpolating an already resampled 12-bit table.
#[derive(Debug, Clone)]
pub(super) enum Curve<'a> {
    Linear,
    Gamma(f64),
    Samples(std::borrow::Cow<'a, [u8]>),
    Parametric(usize, [f64; 7]),
}

impl<'a> Curve<'a> {
    fn size(tag: &[u8]) -> Option<usize> {
        if tag.len() < 12 {
            return None;
        }
        let bytes = match &tag[..4] {
            b"curv" => {
                let n = word(&tag[8..]);
                if n > 65536 {
                    return None;
                }
                2 * n
            }
            b"para" => 4 * [1, 3, 4, 5, 7].get(usize::from(short(&tag[8..])))?,
            _ => return None,
        };
        Some(12 + bytes)
    }

    fn parse(tag: &'a [u8]) -> Option<Self> {
        let size = Self::size(tag)?;
        // Some display writers include the final zero alignment bytes in
        // the tag size. Never treat them as additional sampled TRC knots.
        if tag[4..8] != [0; 4]
            || (tag.len() != size
                && (tag.len() != size.next_multiple_of(4)
                    || tag.get(size..)?.iter().any(|&v| v != 0)))
        {
            return None;
        }
        let tag = tag.get(..size)?;
        let curve = match &tag[..4] {
            b"curv" => {
                let n = word(&tag[8..]);
                match n {
                    0 => Self::Linear,
                    1 => {
                        let gamma = short(&tag[12..]);
                        if gamma == 0 {
                            return None;
                        }
                        Self::Gamma(f64::from(gamma) / 256.)
                    }
                    _ => {
                        let samples = &tag[12..];
                        if (1..n).any(|i| short(&samples[2 * i..]) < short(&samples[2 * (i - 1)..]))
                        {
                            return None;
                        }
                        Self::Samples(samples.into())
                    }
                }
            }
            b"para" => {
                let kind = short(&tag[8..]) as usize;
                if tag[10..12] != [0; 2] {
                    return None;
                }
                let mut params = [1., 1., 0., 0., 0., 0., 0.];
                for (out, b) in params.iter_mut().zip(tag[12..].chunks_exact(4)) {
                    *out = fixed(b);
                }
                let [g, a, b, c, d, e, f] = params;
                if g <= 0.
                    || a <= 0.
                    || (kind >= 3
                        && (!(0. ..=1.).contains(&d)
                            || c < 0.
                            || a * d + b < 0.
                            || (d > 0. && c * d + f > (a * d + b).powf(g) + e + 0.0001)))
                {
                    return None;
                }
                Self::Parametric(kind, params)
            }
            _ => return None,
        };
        // Allow the rounding error of the fixed-point parameters at white.
        if [0., 1.]
            .iter()
            .any(|&x| !(-0.0001..=1.0001).contains(&curve.evaluate(x)))
        {
            return None;
        }
        Some(curve)
    }

    fn evaluate(&self, x: f64) -> f64 {
        match *self {
            Self::Linear => x,
            Self::Gamma(g) => x.powf(g),
            Self::Samples(ref samples) => {
                let n = samples.len() / 2;
                let pos = x * (n - 1) as f64;
                let i = (pos as usize).min(n - 2);
                let a = f64::from(short(&samples[2 * i..]));
                let b = f64::from(short(&samples[2 * (i + 1)..]));
                (a + (b - a) * (pos - i as f64)) / 65535.
            }
            Self::Parametric(kind, [g, a, b, c, d, e, f]) => match kind {
                0 => x.powf(g),
                1 | 2 => (a * x + b).max(0.).powf(g) + c,
                _ if x >= d => (a * x + b).powf(g) + e,
                _ => c * x + f,
            },
        }
    }

    pub(super) fn linear(&self, x: f64) -> f64 {
        self.evaluate(x.clamp(0., 1.)).clamp(0., 1.)
    }
}

pub(super) fn curves(profile: &[u8]) -> Result<[Curve<'_>; 3]> {
    let error = Unsupported("ICC tone reproduction curves");
    let tags = Profile::parse(profile)
        .and_then(|p| p.curves())
        .ok_or(error)?;
    let [r, g, b] = tags.map(Curve::parse);
    Ok([r.ok_or(error)?, g.ok_or(error)?, b.ok_or(error)?])
}

fn curve(tag: &[u8], levels: usize) -> Option<Vec<f64>> {
    let transfer = Curve::parse(tag)?;
    let values: Vec<_> = (0..levels)
        .map(|i| transfer.linear(i as f64 / (levels - 1) as f64))
        .collect();
    if values.windows(2).any(|v| v[0] > v[1]) {
        return None;
    }
    Some(values)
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

#[cfg(all(test, feature = "encode"))]
mod p214;

#[cfg(all(test, feature = "encode"))]
mod p218;
