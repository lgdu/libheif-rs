// SPDX-License-Identifier: LGPL-3.0-or-later
//! ICC.1 single-channel matrix-free XYZ profiles.
use super::{
    Curve, IccIntent, Result,
    device::{WHITE, inverse, read_xyz, transform, white_scale},
    lut::FROM_D50,
    target::Shaper,
};
use crate::DecodeError::{Invalid, Unsupported};

/// A monochrome display or input profile with a single kTRC and XYZ PCS.
/// The output uses PCS Y, not the luma of gamma-encoded RGB. Device links,
/// Lab PCS and intent-specific LUTs require their own transformations.
#[derive(Debug)]
pub struct IccGray<'a> {
    curve: Curve<'a>,
    inverse: Shaper<'a>,
    white: [f64; 3],
    luminance: [f64; 3],
}
impl<'a> IccGray<'a> {
    /// Select media-relative white for the first three intents. Use the
    /// profile's media white for ICC-absolute colorimetry at full adaptation.
    pub fn from_profile(data: &'a [u8], intent: IccIntent) -> Result<Self> {
        let tags = heif_core::icc_tags(data, *b"GRAY").ok_or(Invalid("ICC gray profile"))?;
        if !matches!(&data[12..16], b"mntr" | b"scnr")
            || &data[20..24] != b"XYZ "
            || !matches!(data[8], 2 | 4)
            || tags
                .keys()
                .any(|k| matches!(&k[..3], b"A2B" | b"B2A" | b"D2B" | b"B2D"))
        {
            return Err(Unsupported("ICC gray device or table"));
        }
        let curve = tags
            .get(b"kTRC")
            .and_then(|t| Curve::parse(t))
            .ok_or(Invalid("ICC gray curve"))?;
        let media = read_xyz(tags.get(b"wtpt").ok_or(Invalid("ICC gray media white"))?)?;
        if media.iter().any(|v| *v <= 0.) {
            return Err(Invalid("ICC gray media white"));
        }
        let scale = if intent == IccIntent::AbsoluteColorimetric
            && (data[8] == 4 || &data[12..16] == b"scnr")
        {
            white_scale(4, media)?
        } else {
            [1.; 3]
        };
        let white = transform(FROM_D50, std::array::from_fn(|i| WHITE[i] * scale[i]));
        let luminance = inverse(FROM_D50).expect("BT.2020 to PCS matrix")[1].map(|k| k / scale[1]);
        Ok(Self {
            inverse: Shaper::new(curve.clone()),
            curve,
            white,
            luminance,
        })
    }
    /// Decode a full-range gray sample without clipping the linear output.
    pub fn linear_bt2020(&self, gray: u16) -> [f64; 3] {
        let value = self.curve.linear(f64::from(gray) / 65535.);
        self.white.map(|v| v * value)
    }
    /// Map linear BT.2020 RGB to a full-range gray code. Clips at the
    /// display boundaries without performing a tone map.
    pub fn encode_bt2020(&self, [r, g, b]: [f64; 3]) -> u16 {
        let [x, y, z] = self.luminance;
        (self.inverse.encode(x * r + y * g + z * b) * 65535.).round() as u16
    }
}
