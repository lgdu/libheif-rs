// SPDX-License-Identifier: LGPL-3.0-or-later
//! Display-referred RGB transforms from the D50 profile connection space.
use super::{
    Curve, IccIntent, Profile, Result,
    device::{Mat3, colorants, inverse, media_scale, transform},
    lut::{ClassicOutput, FROM_D50},
    pipeline::Pipeline,
    short,
};
use crate::DecodeError::{Invalid, Limit, Unsupported};
use crate::hdr::{HdrImage, HdrPrimaries, SdrToneMap, display::Matrix};

// Device shapers keep analytic curves in their original form. Only sampled
// curves store the inverse, computed once when the display target is built.
#[derive(Debug)]
pub(super) struct Shaper<'a>(Curve<'a>);

impl<'a> Shaper<'a> {
    pub(super) fn new(curve: Curve<'a>) -> Self {
        let Curve::Samples(table) = curve else {
            return Self(curve);
        };
        // Match the 4096-node inverse used by Little CMS for matrix profiles.
        // The forward curve is monotone. Advancing past *equal* knots picks
        // the last device code on a plateau, notably the actual black level
        // of log profiles. Walk both tables in one pass, O(n + N).
        const N: usize = 4096;
        let n = table.len() / 2;
        let sample = |i| f64::from(short(&table[2 * i..]));
        let mut inverse = Vec::with_capacity(2 * N);
        let mut hi = 0;
        for i in 0..N {
            let y = i as f64 * 65535. / (N - 1) as f64;
            while hi < n && sample(hi) <= y {
                hi += 1;
            }
            let x = if hi == 0 {
                0.
            } else if hi == n {
                1.
            } else {
                let a = sample(hi - 1);
                ((hi - 1) as f64 + (y - a) / (sample(hi) - a)) / (n - 1) as f64
            };
            inverse.extend_from_slice(&((x * 65535.).round() as u16).to_be_bytes());
        }
        Self(Curve::Samples(inverse.into()))
    }

    pub(super) fn encode(&self, value: f64) -> f64 {
        let y = value.clamp(0., 1.);
        match &self.0 {
            Curve::Linear => y,
            Curve::Gamma(g) => y.powf(1. / g),
            // Sampled display curves interpolate at 16-bit input codes.
            Curve::Samples(_) => self.0.evaluate((y * 65535.).round() / 65535.),
            Curve::Parametric(kind, [g, a, b, c, d, e, f]) => {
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
/// precompute sampled inverse TRCs. LUT profiles use the
/// selected B2A table, including the gamut mapping supplied by that table.
#[derive(Debug)]
pub struct IccTarget<'a>(Target<'a>, [f64; 3]);

#[derive(Debug)]
enum Target<'a> {
    Matrix(Mat3, Box<[Shaper<'a>; 3]>),
    Lut(Box<Pipeline>),
    Classic(Box<ClassicOutput>),
    Float(super::mpe::Pipeline),
}

impl<'a> IccTarget<'a> {
    /// Accept an RGB matrix/TRC display profile with D50 PCS colorants or a
    /// classic XYZ `mft1`/`mft2`, v4 XYZ/Lab `mBA`, or v4.3+ XYZ B2D profile
    /// with `matf`, `clut` and `cvst`. An unsupported or absent intent does
    /// not silently use a different LUT, an A2B inverse or a fallback matrix.
    pub fn from_profile(data: &'a [u8], intent: IccIntent) -> Result<Self> {
        let profile = Profile::parse(data).ok_or(Invalid("ICC RGB target"))?;
        if &data[12..16] != b"mntr" {
            return Err(Unsupported("ICC display target"));
        }
        if let Some(pipeline) = super::mpe::Pipeline::display(data, &profile, intent, true)? {
            return Ok(Self(Target::Float(pipeline), [1.; 3]));
        }
        let scale = media_scale(data, &profile, intent)?.map(f64::recip);
        if let Some(tag) = profile.tags().get(intent.output()) {
            if matches!(&tag[..4], b"mft1" | b"mft2") {
                return Ok(Self(
                    Target::Classic(Box::new(ClassicOutput::parse(data, tag, intent)?)),
                    scale,
                ));
            }
            let pipeline = Pipeline::parse(data, tag, b"mBA ", intent)?;
            return Ok(Self(Target::Lut(Box::new(pipeline)), scale));
        }
        if &data[20..24] != b"XYZ "
            || profile
                .tags()
                .keys()
                .any(|key| matches!(key, b"B2A0" | b"B2A1" | b"B2A2"))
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
        let matrix = inverse(colorants(&profile)?).ok_or(Invalid("ICC target matrix"))?;
        Ok(Self(
            Target::Matrix(matrix, Box::new(curves.map(Shaper::new))),
            scale,
        ))
    }

    // Convert signed, unquantized linear light. The profile connection
    // matrix only depends on the selected working space, not the pixel.
    pub(crate) fn bt2020_encoder(&self) -> impl Fn([f64; 3]) -> [u16; 3] + '_ {
        let to_d50 = inverse(FROM_D50).expect("BT.2020 to PCS matrix");
        move |rgb| self.encode(transform(to_d50, rgb))
    }

    fn encode(&self, xyz: [f64; 3]) -> [u16; 3] {
        let xyz = std::array::from_fn(|i| xyz[i] * self.1[i]);
        let device = match &self.0 {
            Target::Matrix(matrix, curves) => {
                let linear = transform(*matrix, xyz);
                std::array::from_fn(|i| curves[i].encode(linear[i]))
            }
            Target::Lut(lut) => lut.encode(xyz),
            Target::Classic(lut) => lut.encode(xyz),
            Target::Float(lut) => lut.target(xyz),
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
        let encode = target.bt2020_encoder();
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
            result.extend(encode(linear));
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn p214_target_inverts_gamma_and_all_parametric_kinds() {
        for c in [
            Curve::Linear,
            Curve::Gamma(1.8),
            Curve::Parametric(0, [2., 1., 0., 0., 0., 0., 0.]),
            Curve::Parametric(1, [2., 1., -0.25, 0., 0., 0., 0.]),
            Curve::Parametric(2, [2., 1., -0.25, 0.125, 0., 0., 0.]),
            Curve::Parametric(3, [2., 1., 0., 0.25, 0.25, 0., 0.]),
            Curve::Parametric(4, [2., 0.5, 0., 0.0625, 0.25, 0.125, 0.125]),
        ] {
            let shaper = Shaper::new(c);
            for i in 0..=4096 {
                let x = i as f64 / 4096.;
                let y = shaper.0.linear(x);
                assert!((shaper.0.linear(shaper.encode(y)) - y).abs() < 1e-12);
            }
        }
    }

    #[test]
    fn p214_sampled_display_black_white_and_interior_plateaus() {
        // cmsReverseToneCurve + cmsEvalToneCurveFloat, Little CMS 2.16.
        // Include values between the 4096 inverse knots, not just endpoints.
        let check = |knots: &[u16], probes: &[(u16, u16)]| {
            let table: Vec<u8> = knots.iter().flat_map(|v| v.to_be_bytes()).collect();
            let shaper = Shaper::new(Curve::Samples(table.into()));
            for &(code, expected) in probes {
                let actual = (shaper.encode(f64::from(code) / 65535.) * 65535.).round() as u16;
                assert!(
                    actual.abs_diff(expected) <= 1,
                    "{code}: {actual} vs {expected}"
                );
            }
        };
        check(
            &[0, 0, 32768, 65535, 65535],
            &[
                (0, 16384),
                (16, 16392),
                (32768, 32767),
                (65528, 58365),
                (65535, 65535),
            ],
        );
        check(
            &[0, 21845, 21845, 65535],
            &[(21844, 42324), (21845, 43690), (21846, 43690)],
        );
        check(
            &[0, 1024, 45000, 65535],
            &[(1, 21), (1024, 21840), (1025, 21845), (45000, 43691)],
        );
    }
}
