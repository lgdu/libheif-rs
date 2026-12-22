// SPDX-License-Identifier: LGPL-3.0-or-later
// Match the nearest-neighbour RGB24 arithmetic of libheif v1.23.7,
// color-conversion/yuv2rgb.cc and nclx.cc (Copyright (c) 2020, 2023
// Dirk Farin, LGPL-3.0-or-later). Share offsets across each chroma pair.
use crate::{PixelError, Planes};
use heif_core::Nclx;

#[cfg(target_arch = "x86_64")]
mod avx2;

pub(super) fn vectorized() -> bool {
    #[cfg(target_arch = "x86_64")]
    return is_x86_feature_detected!("avx2");
    #[cfg(not(target_arch = "x86_64"))]
    false
}

fn coefficients(matrix: u16) -> Result<[f32; 4], PixelError> {
    let (kr, kb): (f32, f32) = match matrix {
        1 => (0.2126, 0.0722),
        2 => return Ok([1.402, -0.344136, -0.714136, 1.772]),
        4 => (0.30, 0.11),
        5 | 6 => (0.299, 0.114),
        7 => (0.212, 0.087),
        9 => (0.2627, 0.0593),
        _ => return Err(PixelError::UnsupportedMatrix),
    };
    Ok([
        2.0 * (1.0 - kr),
        2.0 * kb * (1.0 - kb) / (kb + kr - 1.0),
        2.0 * kr * (1.0 - kr) / (kb + kr - 1.0),
        2.0 * (1.0 - kb),
    ])
}

fn full_row(dst: &mut [u8], y: &[u8], u: &[u8], v: &[u8], [r, gu, gv, b]: [i32; 4]) {
    for (((out, luma), &cb), &cr) in dst.chunks_mut(6).zip(y.chunks(2)).zip(u).zip(v) {
        let u = cb as i32 - 128;
        let v = cr as i32 - 128;
        let dr = (r * v + 128) >> 8;
        let dg = (gu * u + gv * v + 128) >> 8;
        let db = (b * u + 128) >> 8;
        for (pixel, &l) in out.chunks_exact_mut(3).zip(luma) {
            let l = l as i32;
            pixel[0] = (l + dr).clamp(0, 255) as u8;
            pixel[1] = (l + dg).clamp(0, 255) as u8;
            pixel[2] = (l + db).clamp(0, 255) as u8;
        }
    }
}

fn limited_row(dst: &mut [u8], y: &[u8], u: &[u8], v: &[u8], [r, gu, gv, b]: [f32; 4]) {
    for (x, (pixel, &l)) in dst.chunks_exact_mut(3).zip(y).enumerate() {
        let l = (l as f32 - 16.0) * 1.1689;
        let u = (u[x / 2] as f32 - 128.0) * 1.1429;
        let v = (v[x / 2] as f32 - 128.0) * 1.1429;
        pixel[0] = (l + r * v + 0.5) as u8;
        pixel[1] = (l + gu * u + gv * v + 0.5) as u8;
        pixel[2] = (l + b * u + 0.5) as u8;
    }
}

pub(super) fn rgb(
    planes: &impl Planes,
    w: usize,
    h: usize,
    profile: Nclx,
) -> Result<Vec<u8>, PixelError> {
    let coeffs = coefficients(profile.matrix)?;
    let fixed = coeffs.map(|c| (c * 256.0).round() as i32);
    let mut output = Vec::new();
    output
        .try_reserve_exact(w * h * 3)
        .map_err(|_| PixelError::Limit)?;
    output.resize(w * h * 3, 0);
    #[cfg(target_arch = "x86_64")]
    let avx2 = vectorized();
    for (row, dst) in output.chunks_exact_mut(w * 3).enumerate() {
        let y = planes.row(0, row);
        let u = planes.row(1, row / 2);
        let v = planes.row(2, row / 2);
        if y.len() != w || u.len() != w.div_ceil(2) || v.len() != u.len() {
            return Err(PixelError::Layout);
        }
        #[cfg(target_arch = "x86_64")]
        if avx2 {
            // SAFETY: runtime detection above, both kernels check row bounds.
            unsafe {
                if profile.full_range {
                    avx2::row(dst, y, u, v, fixed);
                } else {
                    avx2::limited(dst, y, u, v, coeffs);
                }
            }
            continue;
        }
        if profile.full_range {
            full_row(dst, y, u, v, fixed);
        } else {
            limited_row(dst, y, u, v, coeffs);
        }
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limited_black_and_white() {
        let mut rgb = [0; 6];
        limited_row(
            &mut rgb,
            &[16, 235],
            &[128],
            &[128],
            coefficients(1).unwrap(),
        );
        assert_eq!(rgb, [0, 0, 0, 255, 255, 255]);
        assert!(coefficients(14).is_err());
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn avx2_matches_scalar_for_every_chroma_pair_and_tail() {
        if !vectorized() {
            return;
        }
        // Each U/V combination once, two different lumas per pair.
        let y: Vec<_> = (0..131072)
            .map(|i| ((i * 71 + i / 256) & 255) as u8)
            .collect();
        let u: Vec<_> = (0..65536).map(|i| (i & 255) as u8).collect();
        let v: Vec<_> = (0..65536).map(|i| (i >> 8) as u8).collect();
        for matrix in [1, 2, 4, 5, 6, 7, 9] {
            let coeff = coefficients(matrix)
                .unwrap()
                .map(|c| (c * 256.0).round() as i32);
            for w in (1usize..=65).chain([y.len()]) {
                let n = w.div_ceil(2);
                let mut expected = vec![0; w * 3];
                let mut actual = vec![0; w * 3];
                full_row(&mut expected, &y[..w], &u[..n], &v[..n], coeff);
                // SAFETY: runtime detection and exact per-row sizes above.
                unsafe {
                    avx2::row(&mut actual, &y[..w], &u[..n], &v[..n], coeff);
                }
                assert_eq!(expected, actual, "width {w}, matrix {matrix}");
                let float = coefficients(matrix).unwrap();
                limited_row(&mut expected, &y[..w], &u[..n], &v[..n], float);
                // SAFETY: same per-row bounds and AVX2 check as above.
                unsafe {
                    avx2::limited(&mut actual, &y[..w], &u[..n], &v[..n], float);
                }
                assert_eq!(expected, actual, "limited width {w}, matrix {matrix}");
            }
        }
    }
}
