// SPDX-License-Identifier: LGPL-3.0-or-later
//! Classic device CMYK A2B tables. The PCS retains out-of-gamut values
//! until the caller selects a bounded display representation.
use crate::{
    Error::{Invalid, Limit, Unsupported},
    Result,
};

/// Select the exact ICC input table. For the sRGB display functions,
/// perceptual and saturation intents include reference-black adaptation.
/// The PCS accessor always retains the profile's original black.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum InkIntent {
    #[default]
    Perceptual,
    RelativeColorimetric,
    Saturation,
    AbsoluteColorimetric,
}

/// Adapt the PCS black when rendering a perceptual or saturation table to
/// display sRGB. The colorimetric intents always leave black untouched.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum InkBlackPoint {
    /// Keep the hue of the darkest device code (Little CMS 2.18 onwards).
    #[default]
    Device,
    /// Use a neutral black of the same luminance (Little CMS 2.16/2.17).
    Neutral,
    /// Render the raw PCS, useful with legacy v2 display targets.
    None,
}

/// An ICC CMYK scanner or printer profile using a classic four-dimensional
/// lut8Type or lut16Type A2B table with Lab or XYZ connection space.
/// Borrows the profile, including the CLUT and output curves.
#[derive(Debug)]
pub struct InkProfile<'a> {
    samples: &'a [u8],
    bytes: usize,
    side: usize,
    input: Box<[[Axis; 256]; 4]>,
    base: usize,
    output: usize,
    length: usize,
    lab: bool,
    scale: [f64; 3],
    black: [f64; 3],
}

#[derive(Clone, Copy, Debug, Default)]
struct Axis {
    cell: usize,
    fraction: f64,
}

fn word(data: &[u8], offset: usize) -> usize {
    usize::from(u16::from_be_bytes([data[offset], data[offset + 1]]))
}

fn fixed(data: &[u8], i: usize) -> f64 {
    f64::from(i32::from_be_bytes(data[i..i + 4].try_into().unwrap())) / 65536.
}
const D50: [f64; 3] = [0.9642, 1., 0.8249];

fn lab_inverse(x: f64) -> f64 {
    if x > 6. / 29. {
        x * x * x
    } else {
        (116. * x - 16.) * (27. / 24389.)
    }
}

// CMYK subtractive black is all four plates fully covered. Constrain
// unusually light endpoints in L*, preserving a* and b* in device mode.
fn display_black(xyz: [f64; 3], policy: InkBlackPoint) -> Result<[f64; 3]> {
    if policy == InkBlackPoint::Neutral {
        let y = xyz[1];
        return Ok(if (0.0..=lab_inverse(66. / 116.)).contains(&y) {
            D50.map(|w| w * y)
        } else {
            [0.; 3]
        });
    }
    let fy = |t: f64| {
        if t > (6_f64 / 29.).powi(3) {
            t.cbrt()
        } else {
            (t * (24389. / 27.) + 16.) / 116.
        }
    };
    let y = fy(xyz[1]);
    let new_y = if y > 111. / 116. {
        16. / 116.
    } else {
        y.clamp(16. / 116., 66. / 116.)
    };
    let black: [f64; 3] =
        std::array::from_fn(|i| D50[i] * lab_inverse(fy(xyz[i] / D50[i]) + new_y - y));
    if (0..3).any(|i| black[i] >= D50[i]) {
        return Err(Invalid("ICC ink black point"));
    }
    Ok(black)
}

impl<'a> InkProfile<'a> {
    /// Validate the complete profile directory and the requested table.
    pub fn parse(profile: &'a [u8], intent: InkIntent) -> Result<Self> {
        Self::parse_with_black_point(profile, intent, InkBlackPoint::default())
    }

    /// Select an explicit display-black policy. The source PCS is identical
    /// under all three policies and remains available via `xyz_d50`.
    pub fn parse_with_black_point(
        profile: &'a [u8],
        intent: InkIntent,
        policy: InkBlackPoint,
    ) -> Result<Self> {
        if profile.len() > 16 << 20 {
            return Err(Limit);
        }
        let tags = heif_core::icc_tags(profile, *b"CMYK").ok_or(Invalid("CMYK ICC directory"))?;
        if !matches!(&profile[12..16], b"prtr" | b"scnr") || !matches!(profile[8], 2 | 4) {
            return Err(Unsupported("ICC ink device or version"));
        }
        let lab = match &profile[20..24] {
            b"Lab " => true,
            b"XYZ " => false,
            _ => return Err(Unsupported("ICC ink connection space")),
        };
        let key = match intent {
            InkIntent::Perceptual => b"A2B0",
            InkIntent::RelativeColorimetric | InkIntent::AbsoluteColorimetric => b"A2B1",
            InkIntent::Saturation => b"A2B2",
        };
        if tags
            .keys()
            .any(|k| matches!(k, b"D2B0" | b"D2B1" | b"D2B2" | b"D2B3"))
        {
            return Err(Unsupported("ICC multi-process ink transform"));
        }
        let tag = *tags.get(key).ok_or(Unsupported("missing ICC ink intent"))?;
        let (bytes, offset, inputs, length) = match &tag[..4] {
            b"mft1" if tag.len() >= 48 => (1, 48, 256, 256),
            b"mft2" if tag.len() >= 52 => (2, 52, word(tag, 48), word(tag, 50)),
            b"mft1" | b"mft2" => return Err(Invalid("short ICC ink table")),
            _ => return Err(Unsupported("ICC ink table type")),
        };
        let side = usize::from(tag[10]);
        if tag[4..8] != [0; 4]
            || tag[8..10] != [4, 3]
            || side < 2
            || tag[11] != 0
            || !(2..=4096).contains(&inputs)
            || !(2..=4096).contains(&length)
        {
            return Err(Invalid("ICC ink table dimensions"));
        }
        // This matrix is only meaningful for XYZ input.
        for i in 0..9 {
            if fixed(tag, 12 + i * 4) != if i % 4 == 0 { 1. } else { 0. } {
                return Err(Unsupported("ICC ink input matrix"));
            }
        }
        let base = 4 * inputs;
        let n = side
            .checked_pow(4)
            .and_then(|v| v.checked_mul(3))
            .ok_or(Limit)?;
        let output = base.checked_add(n).ok_or(Limit)?;
        let expected = output
            .checked_add(3 * length)
            .and_then(|v| v.checked_mul(bytes))
            .ok_or(Limit)?;
        let samples = &tag[offset..];
        if expected != samples.len() {
            return Err(Invalid("ICC ink table size"));
        }
        let mut scale = [1.; 3];
        if intent == InkIntent::AbsoluteColorimetric {
            let t = *tags.get(b"wtpt").ok_or(Invalid("ICC ink media white"))?;
            if t.len() != 20 || &t[..8] != b"XYZ \0\0\0\0" {
                return Err(Invalid("ICC ink wtpt"));
            }
            for (i, x) in scale.iter_mut().enumerate() {
                *x = fixed(t, 8 + i * 4) / D50[i];
                if *x <= 0. {
                    return Err(Invalid("ICC ink white point"));
                }
            }
        }
        let mut this = Self {
            samples,
            bytes,
            side,
            base,
            output,
            length,
            lab,
            scale,
            black: [0.; 3],
            input: Box::new([[Axis::default(); 256]; 4]),
        };
        for channel in 0..4 {
            for i in 0..256 {
                let x = this.curve(inputs * channel, inputs, i as f64 / 255.) * (side - 1) as f64;
                let cell = (x as usize).min(side - 2);
                this.input[channel][i] = Axis {
                    cell,
                    fraction: x - cell as f64,
                };
            }
        }
        if policy != InkBlackPoint::None
            && matches!(intent, InkIntent::Perceptual | InkIntent::Saturation)
        {
            this.black = if profile[8] == 4 {
                // Perceptual reference medium black for ICC v4 LUTs.
                [0.00336, 0.0034731, 0.00287]
            } else {
                display_black(this.xyz_d50([255; 4]), policy)?
            };
        }
        Ok(this)
    }

    fn sample(&self, i: usize) -> f64 {
        if self.bytes == 1 {
            f64::from(self.samples[i]) / 255.
        } else {
            word(self.samples, i * 2) as f64 / 65535.
        }
    }

    fn curve(&self, offset: usize, n: usize, value: f64) -> f64 {
        let x = value.clamp(0., 1.) * (n - 1) as f64;
        let i = (x as usize).min(n - 2);
        let a = self.sample(offset + i);
        a + (self.sample(offset + i + 1) - a) * (x - i as f64)
    }

    fn pcs(&self, ink: [u8; 4]) -> [f64; 3] {
        let axes: [_; 4] = std::array::from_fn(|i| self.input[i][usize::from(ink[i])]);
        let side = self.side;
        let base = self.base + 3 * axes.iter().fold(0, |offset, x| offset * side + x.cell);
        // Linear interpolation in C between two tetrahedra in M,Y,K.
        // Keep each fraction paired with its own sample stride.
        let mut steps = [
            (axes[1].fraction, 3 * side * side),
            (axes[2].fraction, 3 * side),
            (axes[3].fraction, 3),
        ];
        steps.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
        let mix = |mut pos: usize| {
            let mut a = self.sample(pos);
            let mut value = a;
            for (weight, stride) in steps {
                pos += stride;
                let b = self.sample(pos);
                value += weight * (b - a);
                a = b;
            }
            value
        };
        std::array::from_fn(|i| {
            let a = mix(base + i);
            let b = mix(base + i + 3 * side * side * side);
            self.curve(
                self.output + i * self.length,
                self.length,
                a + axes[0].fraction * (b - a),
            )
        })
    }

    /// Unclipped XYZ on the ICC D50 connection space. The absolute intent
    /// additionally scales by the physical medium's white point.
    pub fn xyz_d50(&self, ink: [u8; 4]) -> [f64; 3] {
        let pcs = self.pcs(ink);
        let xyz = if self.lab {
            // Legacy lut16Type uses 0xff00 for L*=100 and 0x8000 for neutral.
            let [l, a, b] = pcs.map(|v| v * if self.bytes == 1 { 255. } else { 65535. / 256. });
            let y = (l * (100. / 255.) + 16.) / 116.;
            [
                D50[0] * lab_inverse(y + (a - 128.) / 500.),
                lab_inverse(y),
                D50[2] * lab_inverse(y - (b - 128.) / 200.),
            ]
        } else {
            pcs.map(|v| v * 65535. / 32768.)
        };
        std::array::from_fn(|i| xyz[i] * self.scale[i])
    }

    /// Unclipped linear sRGB. Negative values and values above 1 are retained.
    pub fn linear_srgb(&self, ink: [u8; 4]) -> [f64; 3] {
        let xyz = self.xyz_d50(ink);
        let [x, y, z] =
            std::array::from_fn(|i| (xyz[i] - self.black[i]) * D50[i] / (D50[i] - self.black[i]));
        [
            3.1338561 * x - 1.6168667 * y - 0.4906146 * z,
            -0.9787684 * x + 1.9161415 * y + 0.0334540 * z,
            0.0719453 * x - 0.2289914 * y + 1.4052427 * z,
        ]
    }

    /// Interleaved CMYK8 to interleaved sRGB8. Clips only at the destination.
    pub fn to_srgb(&self, inks: &[u8]) -> Result<Vec<u8>> {
        if inks.len() % 4 != 0 {
            return Err(Invalid("CMYK raster length"));
        }
        if inks.len() / 4 > crate::MAX_PIXELS as usize {
            return Err(Limit);
        }
        let mut rgb = Vec::new();
        rgb.try_reserve_exact(inks.len() / 4 * 3)
            .map_err(|_| Limit)?;
        for pixel in inks.chunks_exact(4) {
            rgb.extend(self.linear_srgb(pixel.try_into().unwrap()).map(|x| {
                let x = x.clamp(0., 1.);
                let v = if x <= 0.0031308 {
                    12.92 * x
                } else {
                    1.055 * x.powf(1. / 2.4) - 0.055
                };
                (255. * v).round() as u8
            }));
        }
        Ok(rgb)
    }
}
