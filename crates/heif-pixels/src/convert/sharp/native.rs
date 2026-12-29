// SPDX-License-Identifier: LGPL-3.0-or-later
//! Opt-in libwebp adapter used by native compatibility builds.
use super::*;

#[repr(C)]
struct ColorSpace {
    kr: f32,
    kb: f32,
    depth: i32,
    range: i32,
}

type Matrix = [[i32; 4]; 3];

unsafe extern "C" {
    fn SharpYuvComputeConversionMatrix(space: *const ColorSpace, matrix: *mut Matrix);
    fn SharpYuvConvert(
        r: *const u8,
        g: *const u8,
        b: *const u8,
        step: i32,
        stride: i32,
        input_depth: i32,
        y: *mut u8,
        y_stride: i32,
        u: *mut u8,
        u_stride: i32,
        v: *mut u8,
        v_stride: i32,
        output_depth: i32,
        width: i32,
        height: i32,
        matrix: *const Matrix,
    ) -> i32;
}

pub(super) fn run<I: Sample, O: Sample>(
    rgb: Rgb<'_, I>,
    out: Yuv420<'_, O>,
    (kr, kb): (f32, f32),
    full: bool,
) -> Result<(), PixelError> {
    // C uses input samples as lookup indices. Check visible samples only.
    if matches!(rgb.depth, 10 | 12) {
        for plane in rgb.channels {
            for y in 0..rgb.height {
                let row = &plane[y * rgb.stride..];
                if (0..rgb.width).any(|x| row[x * rgb.step].into() >= 1 << rgb.depth) {
                    return Err(PixelError::Layout);
                }
            }
        }
    }
    let space = ColorSpace {
        kr,
        kb,
        depth: i32::from(out.depth),
        range: i32::from(!full),
    };
    let mut matrix = [[0; 4]; 3];
    let as_bytes = |s: usize| {
        s.checked_mul(size_of::<I>())
            .and_then(|v| i32::try_from(v).ok())
            .ok_or(PixelError::Layout)
    };
    let step = as_bytes(rgb.step)?;
    let stride = as_bytes(rgb.stride)?;
    let y_stride = (out.y.stride * size_of::<O>()) as i32;
    let uv_stride = (out.u.stride * size_of::<O>()) as i32;
    let [r, g, b] = rgb.channels;
    // SAFETY: SharpRgb::convert checked each channel's last complete sample
    // and normalized any non-native input. The three nonoverlapping planes
    // were split from the exact I420 allocation. Its pixel cap bounds every
    // C dimension and output byte stride. Neither call retains the slices.
    let ok = unsafe {
        SharpYuvComputeConversionMatrix(&space, &mut matrix);
        SharpYuvConvert(
            r.as_ptr().cast(),
            g.as_ptr().cast(),
            b.as_ptr().cast(),
            step,
            stride,
            i32::from(rgb.depth),
            out.y.data.as_mut_ptr().cast(),
            y_stride,
            out.u.data.as_mut_ptr().cast(),
            uv_stride,
            out.v.data.as_mut_ptr().cast(),
            uv_stride,
            space.depth,
            rgb.width as i32,
            rgb.height as i32,
            &matrix,
        )
    };
    if ok == 0 {
        Err(PixelError::Layout)
    } else {
        Ok(())
    }
}
