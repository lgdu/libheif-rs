// SPDX-License-Identifier: LGPL-3.0-or-later
//! Display-referred RGB transforms from the D50 profile connection space.
use super::{Curve, IccIntent, Profile, Result, fixed, lut::FROM_D50, pipeline::Pipeline, short};
use crate::DecodeError::{Invalid, Limit, Unsupported};
use crate::hdr::{HdrImage, HdrPrimaries, SdrToneMap, display::Matrix};

type Mat3 = [[f64; 3]; 3];

fn inverse([[a, b, c], [d, e, f], [g, h, i]]: Mat3) -> Option<Mat3> {
    let adj = [
        [e * i - f * h, c * h - b * i, b * f - c * e],
        [f * g - d * i, a * i - c * g, c * d - a * f],
        [d * h - e * g, b * g - a * h, a * e - b * d],
    ];
    let det = a * adj[0][0] + b * adj[1][0] + c * adj[2][0];
    (det.abs() > 1e-10).then(|| adj.map(|row| row.map(|v| v / det)))
}

fn transform(m: Mat3, [r, g, b]: [f64; 3]) -> [f64; 3] {
    m.map(|[x, y, z]| r * x + g * y + b * z)
}

impl Curve<'_> {
    // Invert a monotone shaper. On an interior plateau choose the first
    // matching code, preserving black and white at the two endpoints.
    fn encode(&self, value: f64) -> f64 {
        let y = value.clamp(0., 1.);
        match self {
            Self::Linear => y,
            Self::Gamma(g) => y.powf(1. / g),
            Self::Samples(table) => {
                let n = table.len() / 2;
                let sample = |i| f64::from(short(&table[2 * i..]));
                let target = y * 65535.;
                if target <= sample(0) {
                    return 0.;
                }
                if target >= sample(n - 1) {
                    return 1.;
                }
                let (mut lo, mut hi) = (0, n - 1);
                while hi > lo + 1 {
                    let mid = (lo + hi) / 2;
                    if sample(mid) < target {
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                (lo as f64 + (target - sample(lo)) / (sample(hi) - sample(lo))) / (n - 1) as f64
            }
            Self::Parametric(kind, [g, a, b, c, d, e, f]) => {
                let power = |v: f64| (v.max(0.).powf(1. / g) - b) / a;
                match kind {
                    0 => y.powf(1. / g),
                    1 | 2 if y <= *c => 0.,
                    1 | 2 => power(y - c),
                    _ if *d > 0. && y <= *f => 0.,
                    _ if y < c * d + f && *c > 0. => (y - f) / c,
                    _ => power(y - e).max(*d),
                }
                .clamp(0., 1.)
            }
        }
    }
}

/// A reusable RGB display transform for [HdrImage::to_icc16]. Matrix profiles
/// borrow sampled TRCs from the supplied ICC bytes. LUT profiles use the
/// selected B2A table, including the gamut mapping supplied by that table.
#[derive(Debug)]
pub struct IccTarget<'a>(Target<'a>);

#[derive(Debug)]
enum Target<'a> {
    Matrix(Mat3, Box<[Curve<'a>; 3]>),
    Lut(Box<Pipeline>),
}

impl<'a> IccTarget<'a> {
    /// Accept an RGB matrix/TRC display profile with D50 PCS colorants or a
    /// v4 XYZ/Lab `mBA` profile. An unsupported or absent B2A intent does
    /// not silently use a different LUT, an A2B inverse or a fallback matrix.
    pub fn from_profile(data: &'a [u8], intent: IccIntent) -> Result<Self> {
        let profile = Profile::parse(data).ok_or(Invalid("ICC RGB target"))?;
        if &data[12..16] != b"mntr" {
            return Err(Unsupported("ICC display target"));
        }
        if let Some(tag) = profile.tags().get(intent.output()) {
            let pipeline = Pipeline::parse(data, tag, b"mBA ", intent)?;
            return Ok(Self(Target::Lut(Box::new(pipeline))));
        }
        if &data[20..24] != b"XYZ "
            || profile.tags().keys().any(|key| {
                matches!(
                    key,
                    b"B2A0" | b"B2A1" | b"B2A2" | b"B2D0" | b"B2D1" | b"B2D2" | b"B2D3"
                )
            })
        {
            return Err(Unsupported("missing ICC B2A intent"));
        }
        let curves = profile.curves().ok_or(Unsupported("ICC target shapers"))?;
        let [r, g, b] = curves.map(Curve::parse);
        let err = Invalid("ICC target shapers");
        let curves = [r.ok_or(err)?, g.ok_or(err)?, b.ok_or(err)?];
        if curves.iter().any(|c| c.linear(0.) >= c.linear(1.)) {
            return Err(err);
        }
        let err = Invalid("ICC target matrix");
        let mut columns = [[0.; 3]; 3];
        for (column, key) in columns.iter_mut().zip([b"rXYZ", b"gXYZ", b"bXYZ"]) {
            let tag = profile.tags().get(key).ok_or(err)?;
            if tag.len() != 20 || &tag[..8] != b"XYZ \0\0\0\0" {
                return Err(err);
            }
            *column = std::array::from_fn(|i| fixed(&tag[8 + i * 4..]));
        }
        let m = std::array::from_fn(|i| columns.map(|col| col[i]));
        if transform(m, [1.; 3])
            .into_iter()
            .zip([0.9642, 1., 0.8249])
            .any(|(x, w)| (x - w).abs() > 0.005)
        {
            return Err(Unsupported("ICC target white"));
        }
        Ok(Self(Target::Matrix(
            inverse(m).ok_or(err)?,
            Box::new(curves),
        )))
    }

    fn encode(&self, xyz: [f64; 3]) -> [u16; 3] {
        let device = match &self.0 {
            Target::Matrix(matrix, curves) => {
                let linear = transform(*matrix, xyz);
                std::array::from_fn(|i| curves[i].encode(linear[i]))
            }
            Target::Lut(lut) => lut.encode(xyz),
        };
        device.map(|v| (v * 65535.).round() as u16)
    }
}

impl HdrImage {
    /// Convert this rendered linear image to interleaved full-range RGB16
    /// in the supplied display profile. Keep the target ICC with these codes.
    /// `source` describes the primaries of this image after any gain mapping.
    ///
    /// `target_headroom` is peak luminance divided by reference white, e.g.
    /// 1 for SDR or 2 for one extra stop. Reinhard uses a common gain on
    /// linear luminance only if the image exceeds that peak. Clip omits
    /// highlight compression. Targets with a matrix use component clipping;
    /// a B2A LUT may implement its own perceptual gamut mapping.
    pub fn to_icc16(
        &self,
        source: HdrPrimaries,
        target: &IccTarget<'_>,
        mapping: SdrToneMap,
        target_headroom: f32,
    ) -> Result<Vec<u16>> {
        self.validate()?;
        if !target_headroom.is_finite() || target_headroom < 1. {
            return Err(Invalid("ICC target headroom"));
        }
        let peak = f64::from(self.headroom) / f64::from(target_headroom);
        let mut result = Vec::new();
        result
            .try_reserve_exact(self.rgb16_le.len() / 2)
            .map_err(|_| Limit)?;
        let matrix = Matrix::between(source, HdrPrimaries::Bt2020);
        let to_d50 = inverse(FROM_D50).expect("BT.2020 to PCS matrix");
        for p in self.rgb16_le.chunks_exact(6) {
            let rgb =
                [0, 2, 4].map(|i| f64::from(u16::from_le_bytes([p[i], p[i + 1]])) * peak / 65535.);
            let mut linear = matrix.as_ref().map_or(rgb, |m| transform(m.1, rgb));
            if mapping == SdrToneMap::Reinhard && peak > 1. {
                let [r, g, b] = linear;
                let y = (0.2627 * r + 0.678 * g + 0.0593 * b).max(0.);
                let scale = (1. + y / (peak * peak)) / (1. + y);
                linear = linear.map(|x| x * scale);
            }
            result.extend(target.encode(transform(to_d50, linear)));
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn p214_target_inverts_gamma_knots_and_all_parametric_kinds() {
        let knots = [0u16, 1024, 45000, 65535].map(u16::to_be_bytes).concat();
        for c in [
            Curve::Linear,
            Curve::Gamma(1.8),
            Curve::Samples(knots.as_slice().into()),
            Curve::Parametric(0, [2., 1., 0., 0., 0., 0., 0.]),
            Curve::Parametric(1, [2., 1., -0.25, 0., 0., 0., 0.]),
            Curve::Parametric(2, [2., 1., -0.25, 0.125, 0., 0., 0.]),
            Curve::Parametric(3, [2., 1., 0., 0.25, 0.25, 0., 0.]),
            Curve::Parametric(4, [2., 0.5, 0., 0.0625, 0.25, 0.125, 0.125]),
        ] {
            for i in 0..=4096 {
                let x = i as f64 / 4096.;
                let y = c.linear(x);
                assert!((c.linear(c.encode(y)) - y).abs() < 1e-12);
            }
        }
        let plateau = [0u16, 12000, 12000, 65535].map(u16::to_be_bytes).concat();
        let c = Curve::Samples(plateau.into());
        assert_eq!(c.encode(12000. / 65535.), 1. / 3.);
        assert_eq!(c.encode(-0.5), 0.);
        assert_eq!(c.encode(1.5), 1.);
    }
}
