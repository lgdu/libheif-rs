// SPDX-License-Identifier: LGPL-3.0-or-later
// Match the planar RGB route in libheif v1.23.7, color-conversion/{yuv2rgb,
// rgb2yuv}.cc and nclx.cc (Copyright (c) 2020, 2023 Dirk Farin).
use super::{Format, PixelError, PlanarImage, PlanarInfo, reserve_pixels};

/// Use the RGB route for supported YCbCr matrices. For other color models
/// leave the sample-only path in charge of conversion and validation.
pub(super) fn via_rgb(
    image: &PlanarImage,
    target: Format,
) -> Result<Option<PlanarImage>, PixelError> {
    // libheif resolves an unspecified output matrix to BT.601 in the
    // conversion state. The first step still reads the original input
    // profile, including its rounded coefficients for matrix 2.
    let (kr, kb): (f32, f32) = match image.source_color.matrix {
        1 => (0.2126, 0.0722),
        2 | 5 | 6 => (0.299, 0.114),
        4 => (0.30, 0.11),
        7 => (0.212, 0.087),
        9 => (0.2627, 0.0593),
        _ => return Ok(None),
    };
    image.validate()?;
    let [r_cr, g_cb, g_cr, b_cb] = crate::color::coefficients(image.source_color.matrix)?;
    // Keep the f32 operation order on each side of the RGB rounding step.
    let y_g = 1.0 - kr - kb;
    let cb_r = -kr / (1.0 - kb) / 2.0;
    let cb_g = -y_g / (1.0 - kb) / 2.0;
    let cr_g = -y_g / (1.0 - kr) / 2.0;
    let cr_b = -kb / (1.0 - kr) / 2.0;
    let (w, h) = (image.width as usize, image.height as usize);
    let cw = w.div_ceil(2);
    let src_dy = image.format.chroma_divisor_y();
    let dst_dy = target.chroma_divisor_y();
    let src_plane = cw * h.div_ceil(src_dy);
    let dst_plane = cw * h.div_ceil(dst_dy);
    let bps = target.bytes_per_sample();
    let full = image.source_color.full_range;
    let center = (1 << (target.bit_depth() - 1)) as f32;
    let black = center / 8.0;
    let max = (2.0 * center - 1.0) as u16;
    let clip = |v: f32| ((v + 0.5) as u16).min(max);
    let read = |i: usize| {
        if bps == 1 {
            image.bytes[i] as f32
        } else {
            u16::from_le_bytes([image.bytes[2 * i], image.bytes[2 * i + 1]]) as f32
        }
    };
    let rgb = |x: usize, y: usize| {
        let uv = w * h + y / src_dy * cw + x / 2;
        let mut l = read(y * w + x);
        let mut u = read(uv) - center;
        let mut v = read(uv + src_plane) - center;
        if !full {
            l = (l - black) * 1.1689;
            u *= 1.1429;
            v *= 1.1429;
        }
        [
            clip(l + r_cr * v) as f32,
            clip(l + g_cb * u + g_cr * v) as f32,
            clip(l + b_cb * u) as f32,
        ]
    };

    let size =
        PlanarInfo::required_bytes(image.width, image.height, target).ok_or(PixelError::Limit)?;
    let mut bytes = reserve_pixels(size)?;
    bytes.resize(size, 0);
    let mut put = |i: usize, v: f32| {
        bytes[i * bps..(i + 1) * bps].copy_from_slice(&clip(v).to_le_bytes()[..bps]);
    };

    // Fuse both passes in one output chroma block. 4:2:2 samples the
    // left pixel. 4:2:0 averages RGB over 2x2, replicating missing edges
    // (equivalently, average just the 1, 2 or 4 available pixels).
    for y in (0..h).step_by(dst_dy) {
        for x in (0..w).step_by(2) {
            let mut sum = [0.0; 3];
            let mut count = 0.0;
            for j in y..(y + dst_dy).min(h) {
                for i in x..(x + 2).min(w) {
                    let [r, g, b] = rgb(i, j);
                    let l = r * kr + g * y_g + b * kb;
                    put(j * w + i, if full { l } else { l * 219.0 / 256.0 + black });
                    if i == x || dst_dy == 2 {
                        sum[0] += r;
                        sum[1] += g;
                        sum[2] += b;
                        count += 1.0;
                    }
                }
            }
            let [r, g, b] = sum.map(|v| v / count);
            let cb = r * cb_r + g * cb_g + b * 0.5;
            let cr = r * 0.5 + g * cr_g + b * cr_b;
            let uv = w * h + y / dst_dy * cw + x / 2;
            let code = |v: f32| center + if full { v } else { v * 224.0 / 256.0 };
            put(uv, code(cb));
            put(uv + dst_plane, code(cr));
        }
    }
    Ok(Some(PlanarImage {
        width: image.width,
        height: image.height,
        source_color: image.source_color,
        format: target,
        bytes,
    }))
}
