// SPDX-License-Identifier: LGPL-3.0-or-later
//! Convert each overlay source to a common D65 linear RGB space before
//! compositing. Keep signed and above-white values until final output.
use super::{
    HdrPrimaries, Invalid, Result, Unsupported, applied, display::Matrix, icc, linear_srgb,
};
use heif_core::Nclx;

#[derive(Clone, Copy)]
pub(crate) struct Signal<'a> {
    pub color: Nclx,
    pub icc: Option<&'a [u8]>,
}

enum Input<'a> {
    Transfer(u16),
    Curves([icc::Curve<'a>; 3]),
    Lut(icc::IccLut),
}

pub(crate) struct Conversion<'a> {
    input: Input<'a>,
    matrix: Option<Matrix>,
}

impl<'a> Signal<'a> {
    pub(crate) fn conversion(self, target: HdrPrimaries) -> Result<Conversion<'a>> {
        if let Some(icc) = self.icc {
            let profile = heif_core::RgbIccProfile::parse(icc).ok_or(Invalid("ICC RGB profile"))?;
            if profile.tags().contains_key(b"A2B0") {
                // A2B0 includes its own input shapers and source primaries.
                if self.color.primaries != 2 || self.color.transfer != 2 {
                    return Err(Unsupported("explicit NCLX with ICC LUT"));
                }
                return Ok(Conversion {
                    input: Input::Lut(icc::IccLut::from_profile(icc)?),
                    matrix: Matrix::between(HdrPrimaries::Bt2020, target),
                });
            }
        }
        let source = HdrPrimaries::for_base(Some(self.color), self.icc)?;
        let transfer = icc::transfer(Some(self.color), self.icc);
        if self.icc.is_some() && self.color.transfer != 2 && self.color.transfer != transfer {
            return Err(Invalid("conflicting ICC and NCLX transfer"));
        }
        let input = match (transfer, self.icc) {
            (2, Some(profile)) => Input::Curves(icc::curves(profile)?),
            (1 | 8 | 13 | 14 | 15 | 16, _) => Input::Transfer(transfer),
            (18, _) if source == HdrPrimaries::Bt2020 => Input::Transfer(transfer),
            _ => return Err(Unsupported("overlay transfer")),
        };
        Ok(Conversion {
            input,
            matrix: Matrix::between(source, target),
        })
    }
}

impl Conversion<'_> {
    // Alpha multiplication in a prem item happened in the encoded domain.
    // Undo it before applying the transfer curve, then associate in linear RGB.
    pub(crate) fn map(&self, codes: [f64; 3], a: f64, prem: bool) -> [f32; 4] {
        if a == 0. {
            return [0.; 4];
        }
        let rgb = if prem {
            codes.map(|v| (v / a).min(1.))
        } else {
            codes
        };
        let rgb = match &self.input {
            Input::Curves(curves) => std::array::from_fn(|i| curves[i].linear(rgb[i])),
            Input::Lut(lut) => lut.linear_bt2020(rgb.map(|x| (x * 65535.).round() as u16)),
            Input::Transfer(transfer) => match *transfer {
                8 => rgb,
                13 => rgb.map(linear_srgb),
                16 => rgb.map(applied::pq),
                18 => {
                    let scene = rgb.map(applied::hlg_scene);
                    let y = 0.2627 * scene[0] + 0.6780 * scene[1] + 0.0593 * scene[2];
                    let scale = (1000. / 203.) * y.powf(0.2);
                    scene.map(|x| x * scale)
                }
                1 | 14 | 15 => {
                    let (alpha, beta) = if *transfer == 15 {
                        (1.0993, 0.0181)
                    } else {
                        (1.099, 0.018)
                    };
                    rgb.map(|x| {
                        if x < 4.5 * beta {
                            x / 4.5
                        } else {
                            ((x + alpha - 1.) / alpha).powf(1. / 0.45)
                        }
                    })
                }
                _ => unreachable!(),
            },
        };
        let [r, g, b] = self.matrix.map_or(rgb, |m| {
            m.1.map(|[x, y, z]| x * rgb[0] + y * rgb[1] + z * rgb[2])
        });
        [(r * a) as f32, (g * a) as f32, (b * a) as f32, a as f32]
    }
}
