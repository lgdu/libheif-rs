// SPDX-License-Identifier: LGPL-3.0-or-later
// Match the planar RGB route in libheif v1.23.7, color-conversion/{yuv2rgb,
// rgb2yuv}.cc and nclx.cc (Copyright (c) 2020, 2023 Dirk Farin).
use super::{Format, PixelError, PlanarImage, PlanarInfo, reserve_pixels};
use heif_core::Nclx;

/// Use the RGB route for supported YCbCr matrices. For other color models
/// leave the sample-only path in charge of conversion and validation.
pub(super) fn via_rgb(
    image: &PlanarImage,
    target: Format,
) -> Result<Option<PlanarImage>, PixelError> {
    if !matches!(image.source_color.matrix, 1 | 2 | 4..=7 | 9) {
        return Ok(None);
    }
    image.convert_via_rgb(target, image.source_color).map(Some)
}

impl PlanarImage {
    /// Decode or encode via libheif's integer planar RGB intermediate.
    /// The destination specifies the YCbCr scaling and matrix, not a gamut
    /// or transfer conversion. Matrix zero returns G, B, R in plane order.
    /// An 8-bit destination truncates the rounded RGB intermediate before
    /// the output matrix, matching Op_to_sdr_planes in libheif 1.23.7.
    #[doc(hidden)]
    pub fn convert_via_rgb(&self, target: Format, profile: Nclx) -> Result<Self, PixelError> {
        self.rgb_route::<false>(target, profile, false, false)
    }

    // Packed RGB8 uses a fixed-point inverse and integer chroma averaging.
    pub(crate) fn rgb_route<const FUSED: bool>(
        &self,
        target: Format,
        profile: Nclx,
        packed_input: bool,
        packed_output: bool,
    ) -> Result<Self, PixelError> {
        let image = self;
        if (target.bit_depth() != self.format.bit_depth() && target.bit_depth() != 8)
            || target.plane_count() != 3
            || (profile.matrix == 0 && target.chroma_id() != 3)
            || (self.source_color.matrix == 0 && self.format.chroma_id() != 3)
        {
            return Err(PixelError::Layout);
        }
        // libheif resolves an unspecified output matrix to BT.601 in the
        // conversion state. The first step still reads the original input
        // profile, including its rounded coefficients for matrix 2.
        let (kr, kb): (f32, f32) = match profile.matrix {
            0 => (0., 0.),
            1 => (0.2126, 0.0722),
            2 | 5 | 6 => (0.299, 0.114),
            4 => (0.30, 0.11),
            7 => (0.212, 0.087),
            9 | 10 => (0.2627, 0.0593),
            12 if profile.primaries == 12 => (0.228_974_63, 0.079_286_896),
            _ => return Err(PixelError::UnsupportedMatrix),
        };
        image.validate()?;
        let mono = image.format.plane_count() == 1;
        let gbr = image.source_color.matrix == 0;
        let [r_cr, g_cb, g_cr, b_cb] = if mono || gbr {
            [0.; 4]
        } else {
            crate::color::avif_coefficients(image.source_color)?
        };
        // Keep the f32 operation order on each side of the RGB rounding step.
        let dot = |r: f32, g: f32, b: f32, wr: f32, wg: f32, wb: f32| {
            if FUSED {
                b.mul_add(wb, r.mul_add(wr, g * wg))
            } else {
                r * wr + g * wg + b * wb
            }
        };
        let y_g = 1.0 - kr - kb;
        let cb_r = -kr / (1.0 - kb) / 2.0;
        let cb_g = -y_g / (1.0 - kb) / 2.0;
        let cr_g = -y_g / (1.0 - kr) / 2.0;
        let cr_b = -kb / (1.0 - kr) / 2.0;
        let (w, h) = (image.width as usize, image.height as usize);
        let src_dx = image.format.chroma_divisor();
        let dst_dx = target.chroma_divisor();
        let cw = w.div_ceil(dst_dx);
        let src_cw = w.div_ceil(src_dx);
        let src_dy = image.format.chroma_divisor_y();
        let dst_dy = target.chroma_divisor_y();
        let src_plane = src_cw * h.div_ceil(src_dy);
        let dst_plane = cw * h.div_ceil(dst_dy);
        let src_bps = image.format.bytes_per_sample();
        let bps = target.bytes_per_sample();
        let full = profile.full_range;
        let center = (1 << (target.bit_depth() - 1)) as f32;
        let black = center / 8.0;
        let max = (2.0 * center - 1.0) as u16;
        let clip = |v: f32| ((v + 0.5) as u16).min(max);
        let shift = image.format.bit_depth() - target.bit_depth();
        let input_mid = (1 << (image.format.bit_depth() - 1)) as f32;
        let input_black = input_mid / 8.;
        let input_max = (1u16 << image.format.bit_depth()) - 1;
        let quantize = |v: f32| f32::from(((v + 0.5) as u16).min(input_max) >> shift);
        let read = |i: usize| {
            if src_bps == 1 {
                image.bytes[i] as f32
            } else {
                u16::from_le_bytes([image.bytes[2 * i], image.bytes[2 * i + 1]]) as f32
            }
        };
        let fixed = [r_cr, g_cb, g_cr, b_cb].map(|k| (k * 256.).round() as i32);
        let rgb = |x: usize, y: usize| {
            let mut l = read(y * w + x);
            if mono {
                return [quantize(l); 3];
            }
            let uv = w * h + y / src_dy * src_cw + x / src_dx;
            if gbr {
                let rgb = [read(uv + src_plane), l, read(uv)];
                if image.source_color.full_range {
                    return rgb.map(quantize);
                }
                let [r, g, b] = rgb;
                return [
                    quantize((r - input_black) * 1.1429),
                    quantize((g - input_black) * 1.1689),
                    quantize((b - input_black) * 1.1429),
                ];
            }
            let mut u = read(uv) - input_mid;
            let mut v = read(uv + src_plane) - input_mid;
            if packed_output {
                let [r, gu, gv, b] = fixed;
                let (u, v) = (u as i32, v as i32);
                return [r * v, gu * u + gv * v, b * u]
                    .map(|c| quantize(l + ((c + 128) >> 8) as f32));
            }
            if !image.source_color.full_range {
                l = (l - input_black) * 1.1689;
                u *= 1.1429;
                v *= 1.1429;
            }
            [
                quantize(l + r_cr * v),
                quantize(l + g_cb * u + g_cr * v),
                quantize(l + b_cb * u),
            ]
        };

        let size = PlanarInfo::required_bytes(image.width, image.height, target)
            .ok_or(PixelError::Limit)?;
        let mut bytes = reserve_pixels(size)?;
        bytes.resize(size, 0);
        let mut put = |i: usize, v: f32| {
            bytes[i * bps..(i + 1) * bps].copy_from_slice(&clip(v).to_le_bytes()[..bps]);
        };

        // Fuse both passes in one output chroma block. 4:2:2 samples the
        // left pixel. 4:2:0 averages RGB over 2x2, replicating missing edges
        // (equivalently, average just the 1, 2 or 4 available pixels).
        for y in (0..h).step_by(dst_dy) {
            for x in (0..w).step_by(dst_dx) {
                if profile.matrix == 0 {
                    let i = y * w + x;
                    let [r, g, b] = rgb(x, y);
                    let component = |v: f32| if full { v } else { v * 224. / 256. + black };
                    put(i, if full { g } else { g * 219. / 256. + black });
                    put(i + w * h, component(b));
                    put(i + 2 * w * h, component(r));
                    continue;
                }
                let mut sum = [0.0; 3];
                let mut count = 0.0;
                for j in y..(y + dst_dy).min(h) {
                    for i in x..(x + dst_dx).min(w) {
                        let [r, g, b] = rgb(i, j);
                        let l = dot(r, g, b, kr, y_g, kb);
                        put(
                            j * w + i,
                            if full {
                                l
                            } else if packed_input {
                                (l * 0.85547).round() + black
                            } else {
                                l * 219.0 / 256.0 + black
                            },
                        );
                        if i == x || dst_dy == 2 {
                            sum[0] += r;
                            sum[1] += g;
                            sum[2] += b;
                            count += 1.0;
                        }
                    }
                }
                let [r, g, b] = sum.map(|v| {
                    if packed_input {
                        (v / count).floor()
                    } else {
                        v / count
                    }
                });
                let cb = dot(r, g, b, cb_r, cb_g, 0.5);
                let cr = dot(r, g, b, 0.5, cr_g, cr_b);
                let uv = w * h + y / dst_dy * cw + x / dst_dx;
                let code = |v: f32| center + if full { v } else { v * 224.0 / 256.0 };
                put(uv, code(cb));
                put(uv + dst_plane, code(cr));
            }
        }
        Ok(PlanarImage {
            width: image.width,
            height: image.height,
            source_color: profile,
            format: target,
            bytes,
        })
    }
}
