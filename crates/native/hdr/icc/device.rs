// SPDX-License-Identifier: LGPL-3.0-or-later
//! Matrix/TRC devices and colorimetric media-white adjustment.
use super::{Curve, IccIntent, IccLut, Profile, Result, curves, fixed, lut::FROM_D50};
use crate::DecodeError::{Invalid, Unsupported};

pub(super) type Mat3 = [[f64; 3]; 3];
const WHITE: [f64; 3] = [0.9642, 1., 0.8249];

pub(super) fn transform(m: Mat3, [r, g, b]: [f64; 3]) -> [f64; 3] {
    m.map(|[x, y, z]| r * x + g * y + b * z)
}

pub(super) fn inverse([[a, b, c], [d, e, f], [g, h, i]]: Mat3) -> Option<Mat3> {
    let adj = [
        [e * i - f * h, c * h - b * i, b * f - c * e],
        [f * g - d * i, a * i - c * g, c * d - a * f],
        [d * h - e * g, b * g - a * h, a * e - b * d],
    ];
    let det = a * adj[0][0] + b * adj[1][0] + c * adj[2][0];
    (det.abs() > 1e-10).then(|| adj.map(|row| row.map(|v| v / det)))
}

// Multi-process elements can override an A2B/B2A table or a matrix in
// the same direction. Keep the other direction independently usable.
pub(super) fn check_transform(profile: &Profile<'_>, output: bool) -> Result<()> {
    let prefix = if output { b"B2D" } else { b"D2B" };
    if profile
        .tags()
        .keys()
        .any(|k| k.starts_with(prefix) && matches!(k[3], b'0'..=b'3'))
    {
        return Err(Unsupported("ICC multi-process transform"));
    }
    Ok(())
}

fn xyz(profile: &Profile<'_>, key: &[u8; 4]) -> Result<[f64; 3]> {
    let tag = profile
        .tags()
        .get(key)
        .ok_or(Invalid("missing ICC XYZ tag"))?;
    if tag.len() != 20 || &tag[..8] != b"XYZ \0\0\0\0" {
        return Err(Invalid("ICC XYZ tag"));
    }
    Ok(std::array::from_fn(|i| fixed(&tag[8 + i * 4..])))
}

pub(super) fn colorants(profile: &Profile<'_>) -> Result<Mat3> {
    let [r, g, b] = [b"rXYZ", b"gXYZ", b"bXYZ"].map(|key| xyz(profile, key));
    let columns = [r?, g?, b?];
    let m = std::array::from_fn(|i| columns.map(|col| col[i]));
    if transform(m, [1.; 3])
        .into_iter()
        .zip(WHITE)
        .any(|(x, w)| (x - w).abs() > 0.005)
    {
        return Err(Unsupported("ICC display white"));
    }
    Ok(m)
}

// With full observer adaptation, ICC-absolute XYZ is media-relative XYZ
// scaled by the media white / PCS illuminant. The opposite direction divides
// by this vector. In pre-v4 displays wtpt describes the unadapted monitor,
// whereas the PCS colorants are already adapted to D50 (as in Little CMS).
pub(super) fn media_scale(data: &[u8], p: &Profile<'_>, intent: IccIntent) -> Result<[f64; 3]> {
    if intent != IccIntent::AbsoluteColorimetric {
        return Ok([1.; 3]);
    }
    let white = xyz(p, b"wtpt")?;
    if white.iter().any(|&x| x <= 0.) {
        return Err(Invalid("ICC media white"));
    }
    match data[8] {
        2 | 3 => Ok([1.; 3]),
        // XYZ tags are s15Fixed16. The closest representable D50 must
        // have exactly unit scale, including on the way back to a device.
        4 if white
            .iter()
            .zip(WHITE)
            .all(|(x, w)| (x - w).abs() <= 0.5 / 65536.) =>
        {
            Ok([1.; 3])
        }
        4 => Ok(std::array::from_fn(|i| white[i] / WHITE[i])),
        _ => Err(Unsupported("ICC absolute intent version")),
    }
}

pub(super) fn to_bt2020(data: &[u8], p: &Profile<'_>, intent: IccIntent) -> Result<Mat3> {
    let m = colorants(p)?;
    inverse(m).ok_or(Invalid("ICC source matrix"))?;
    let scale = media_scale(data, p, intent)?;
    Ok(FROM_D50.map(|[x, y, z]| {
        std::array::from_fn(|c| {
            x * scale[0] * m[0][c] + y * scale[1] * m[1][c] + z * scale[2] * m[2][c]
        })
    }))
}

// A v4 linear destination uses a zero black point. For perceptual and
// saturation intents, neutralize the source matrix black at the luminance
// of the darkest code. Discard implausible values above L* 50, as in
// Little CMS. Scaling about D50 becomes a common affine step in BT.2020.
pub(super) fn black_point(p: &Profile<'_>, low: [f64; 3], intent: IccIntent) -> Result<f64> {
    if !intent.reference_black() || low == [0.; 3] {
        return Ok(0.);
    }
    let y = transform(colorants(p)?, low)[1];
    Ok(if (0.0..=(66_f64 / 116.).powi(3)).contains(&y) {
        y
    } else {
        0.
    })
}

pub(super) fn compensate(rgb: [f64; 3], black: f64) -> [f64; 3] {
    if black == 0. {
        rgb
    } else {
        rgb.map(|c| (c - black) / (1. - black))
    }
}

/// Encoded device RGB to linear BT.2020 using an embedded or external display
/// profile. A matrix need not be one of the named HEIF primaries. A profile
/// with a forward LUT must supply the requested intent. No VCGT is applied.
#[derive(Debug)]
pub struct IccSource<'a>(Device<'a>);

#[derive(Debug)]
enum Device<'a> {
    Matrix(Mat3, Box<[Curve<'a>; 3]>, f64),
    Lut(IccLut),
}

impl<'a> IccSource<'a> {
    /// Validate the display profile once before converting a batch of pixels.
    pub fn from_profile(data: &'a [u8], intent: IccIntent) -> Result<Self> {
        let p = Profile::parse(data).ok_or(Invalid("ICC RGB source"))?;
        if &data[12..16] != b"mntr" {
            return Err(Unsupported("ICC display source"));
        }
        if p.tags()
            .keys()
            .any(|k| matches!(k, b"A2B0" | b"A2B1" | b"A2B2"))
        {
            return Ok(Self(Device::Lut(IccLut::from_profile_with_intent(
                data, intent,
            )?)));
        }
        if &data[20..24] != b"XYZ " {
            return Err(Unsupported("ICC matrix PCS"));
        }
        let shapers = curves(data)?;
        if shapers.iter().any(|c| c.linear(0.) >= c.linear(1.)) {
            return Err(Invalid("ICC source shapers"));
        }
        let black = black_point(&p, shapers.each_ref().map(|c| c.linear(0.)), intent)?;
        Ok(Self(Device::Matrix(
            to_bt2020(data, &p, intent)?,
            Box::new(shapers),
            black,
        )))
    }

    /// Transform three full-range device codes, retaining out-of-gamut values.
    pub fn linear_bt2020(&self, rgb: [u16; 3]) -> [f64; 3] {
        match &self.0 {
            Device::Matrix(matrix, curves, black) => compensate(
                transform(
                    *matrix,
                    std::array::from_fn(|i| curves[i].linear(f64::from(rgb[i]) / 65535.)),
                ),
                *black,
            ),
            Device::Lut(lut) => lut.linear_bt2020(rgb),
        }
    }
}
