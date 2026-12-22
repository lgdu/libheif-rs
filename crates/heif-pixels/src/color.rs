// SPDX-License-Identifier: LGPL-3.0-or-later
// Match the nearest-neighbour RGB24 arithmetic of libheif v1.23.7,
// color-conversion/yuv2rgb.cc and nclx.cc (Copyright (c) 2020, 2023
// Dirk Farin, LGPL-3.0-or-later). Share offsets across each chroma pair.
use crate::{Format, PixelError, Planes};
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

#[inline]
fn sample<const TEN: bool>(row: &[u8], x: usize) -> i32 {
    if TEN {
        u16::from_ne_bytes([row[2 * x], row[2 * x + 1]]) as i32
    } else {
        row[x] as i32
    }
}

// For a full-range 4:2:0 RGB24 request libheif first reduces all three
// planes to 8 bits (hdr_sdr.cc), then applies its direct fixed-point kernel.
// Read the high eight bits while loading the row to avoid temporary planes.
fn full_row<const TEN: bool>(
    dst: &mut [u8],
    y: &[u8],
    u: &[u8],
    v: &[u8],
    [r, gu, gv, b]: [i32; 4],
) {
    let shift = if TEN { 2 } else { 0 };
    for (x, out) in dst.chunks_mut(6).enumerate() {
        let cb = (sample::<TEN>(u, x) >> shift) - 128;
        let cr = (sample::<TEN>(v, x) >> shift) - 128;
        let dr = (r * cr + 128) >> 8;
        let dg = (gu * cb + gv * cr + 128) >> 8;
        let db = (b * cb + 128) >> 8;
        for (i, pixel) in out.chunks_exact_mut(3).enumerate() {
            let l = sample::<TEN>(y, 2 * x + i) >> shift;
            pixel[0] = (l + dr).clamp(0, 255) as u8;
            pixel[1] = (l + dg).clamp(0, 255) as u8;
            pixel[2] = (l + db).clamp(0, 255) as u8;
        }
    }
}

#[inline]
fn quantize<const TEN: bool>(c: f32) -> u8 {
    if TEN {
        (((c + 0.5) as u16).min(1023) >> 2) as u8
    } else {
        (c + 0.5) as u8
    }
}

// Limited-range 10-bit converts to RGB at source precision before
// truncation. 4:2:2 and 4:4:4 do so even at full range.
fn float_row<const TEN: bool, const SUB: bool>(
    dst: &mut [u8],
    y: &[u8],
    u: &[u8],
    v: &[u8],
    [r, gu, gv, b]: [f32; 4],
    full: bool,
) {
    let scale = if TEN { 4.0 } else { 1.0 };
    for (x, pixel) in dst.chunks_exact_mut(3).enumerate() {
        let cx = if SUB { x / 2 } else { x };
        let mut l = sample::<TEN>(y, x) as f32;
        let mut cb = sample::<TEN>(u, cx) as f32 - 128.0 * scale;
        let mut cr = sample::<TEN>(v, cx) as f32 - 128.0 * scale;
        if !full {
            l = (l - 16.0 * scale) * 1.1689;
            cb *= 1.1429;
            cr *= 1.1429;
        }
        pixel[0] = quantize::<TEN>(l + r * cr);
        pixel[1] = quantize::<TEN>(l + gu * cb + gv * cr);
        pixel[2] = quantize::<TEN>(l + b * cb);
    }
}

// Identity matrix uses G, B, R plane order with a different limited-range
// scale for green. As with YCbCr, truncate only after source-depth rounding.
fn gbr_row<const TEN: bool>(dst: &mut [u8], g: &[u8], b: &[u8], r: &[u8], full: bool) {
    let shift = if TEN { 2 } else { 0 };
    for (x, pixel) in dst.chunks_exact_mut(3).enumerate() {
        let channel = |plane, scale| {
            let c = sample::<TEN>(plane, x);
            if full {
                (c >> shift) as u8
            } else {
                quantize::<TEN>((c - (16 << shift)) as f32 * scale)
            }
        };
        pixel[0] = channel(r, 1.1429);
        pixel[1] = channel(g, 1.1689);
        pixel[2] = channel(b, 1.1429);
    }
}

// libheif's monochrome.cc copies the same luma to all three channels,
// including for limited range. hdr_sdr.cc discards low bits first.
fn mono_row(dst: &mut [u8], y: &[u8], ten: bool) {
    for (x, pixel) in dst.chunks_exact_mut(3).enumerate() {
        let value = if ten {
            (sample::<true>(y, x) >> 2) as u8
        } else {
            y[x]
        };
        pixel.fill(value);
    }
}

// Scalar conversion needs an initialized slice. On AVX2 this is at most
// the final 31 pixels of each YCbCr row, regardless of image size.
fn scalar_buffer(output: &mut Vec<u8>, pixels: usize) -> &mut [u8] {
    let start = output.len();
    output.resize(start + 3 * pixels, 0);
    &mut output[start..]
}

pub(super) fn rgb(
    planes: &impl Planes,
    w: usize,
    h: usize,
    profile: Nclx,
    format: Format,
) -> Result<Vec<u8>, PixelError> {
    let mono = format.plane_count() == 1;
    let gbr = matches!(format, Format::I444 | Format::I444p10) && profile.matrix == 0;
    let coeffs = if gbr || mono {
        [0.0; 4]
    } else {
        coefficients(profile.matrix)?
    };
    let fixed = coeffs.map(|c| (c * 256.0).round() as i32);
    let mut output = Vec::new();
    output
        .try_reserve_exact(w * h * 3)
        .map_err(|_| PixelError::Limit)?;
    let div = format.chroma_divisor();
    let div_y = format.chroma_divisor_y();
    let bytes = format.bytes_per_sample();
    let full = profile.full_range;
    #[cfg(target_arch = "x86_64")]
    let avx2 = vectorized();
    for row in 0..h {
        let y = planes.row(0, row);
        if y.len() != w * bytes {
            return Err(PixelError::Layout);
        }
        let (u, v): (&[u8], &[u8]) = if mono {
            (&[], &[])
        } else {
            (planes.row(1, row / div_y), planes.row(2, row / div_y))
        };
        if !mono && (u.len() != w.div_ceil(div) * bytes || v.len() != u.len()) {
            return Err(PixelError::Layout);
        }
        if gbr {
            let dst = scalar_buffer(&mut output, w);
            if bytes == 2 {
                gbr_row::<true>(dst, y, u, v, full);
            } else {
                gbr_row::<false>(dst, y, u, v, full);
            }
            continue;
        }
        #[cfg(target_arch = "x86_64")]
        if avx2 {
            // Wait for a valid first row before touching the RGB allocation.
            #[cfg(all(feature = "prefault", target_os = "linux"))]
            if row == 0 && w >= 32 {
                super::prepare_pages(&mut output.spare_capacity_mut()[..w * h * 3]);
            }
            // SAFETY: runtime detection above, all kernels check row bounds.
            unsafe {
                match (format, full) {
                    (Format::I400 | Format::I400p10, _) => avx2::mono(&mut output, y, bytes == 2),
                    (Format::I420, true) => avx2::row::<false>(&mut output, y, u, v, fixed),
                    (Format::I420p10, true) => avx2::row::<true>(&mut output, y, u, v, fixed),
                    (Format::I420, false) | (Format::I422, _) => {
                        avx2::float::<false, true>(&mut output, y, u, v, coeffs, full)
                    }
                    (Format::I420p10, false) | (Format::I422p10, _) => {
                        avx2::float::<true, true>(&mut output, y, u, v, coeffs, full)
                    }
                    (Format::I444, _) => {
                        avx2::float::<false, false>(&mut output, y, u, v, coeffs, full)
                    }
                    (Format::I444p10, _) => {
                        avx2::float::<true, false>(&mut output, y, u, v, coeffs, full)
                    }
                }
            }
            continue;
        }
        let dst = scalar_buffer(&mut output, w);
        match (format, full) {
            (Format::I400 | Format::I400p10, _) => mono_row(dst, y, bytes == 2),
            (Format::I420, true) => full_row::<false>(dst, y, u, v, fixed),
            (Format::I420p10, true) => full_row::<true>(dst, y, u, v, fixed),
            (Format::I420, false) | (Format::I422, _) => {
                float_row::<false, true>(dst, y, u, v, coeffs, full)
            }
            (Format::I420p10, false) | (Format::I422p10, _) => {
                float_row::<true, true>(dst, y, u, v, coeffs, full)
            }
            (Format::I444, _) => float_row::<false, false>(dst, y, u, v, coeffs, full),
            (Format::I444p10, _) => float_row::<true, false>(dst, y, u, v, coeffs, full),
        }
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_rgb_buffer_includes_every_row_and_tail() {
        // A little over 1 MiB, with both partial pages and a scalar tail.
        const W: usize = 1025;
        const H: usize = 343;
        struct Neutral;
        impl Planes for Neutral {
            fn row(&self, plane: usize, row: usize) -> &[u8] {
                match (plane, row % 2) {
                    (0, 0) => &[17; W],
                    (0, _) => &[220; W],
                    _ => &[128; W],
                }
            }
        }
        let nclx = Nclx {
            primaries: 1,
            transfer: 13,
            matrix: 6,
            full_range: true,
        };
        let out = rgb(&Neutral, W, H, nclx, Format::I444).unwrap();
        assert_eq!(out.len(), W * H * 3);
        for (row, pixels) in out.chunks_exact(W * 3).enumerate() {
            assert!(
                pixels
                    .iter()
                    .all(|&c| c == if row % 2 == 0 { 17 } else { 220 })
            );
        }
    }

    #[test]
    fn limited_black_and_white() {
        let mut rgb = [0; 6];
        float_row::<false, true>(
            &mut rgb,
            &[16, 235],
            &[128],
            &[128],
            coefficients(1).unwrap(),
            false,
        );
        assert_eq!(rgb, [0, 0, 0, 255, 255, 255]);
        assert!(coefficients(14).is_err());
    }

    #[test]
    fn identity_matrix_uses_gbr_plane_order() {
        let mut rgb = [0; 6];
        gbr_row::<false>(&mut rgb, &[1, 2], &[3, 4], &[5, 6], true);
        assert_eq!(rgb, [5, 1, 3, 6, 2, 4]);
    }

    #[cfg(target_arch = "x86_64")]
    fn compare<const TEN: bool, const SUB: bool>() {
        if !vectorized() {
            return;
        }
        let bytes = if TEN { 2 } else { 1 };
        let div = if SUB { 2 } else { 1 };
        let samples = |n: usize, f: fn(usize) -> usize| -> Vec<u8> {
            if TEN {
                (0..n)
                    .flat_map(|i| (((f(i) & 255) * 4 + ((i + i / 19) & 3)) as u16).to_ne_bytes())
                    .collect()
            } else {
                (0..n).map(|i| f(i) as u8).collect()
            }
        };
        let y = samples(65536 * div, |i| i * 71 + i / 256);
        let u = samples(65536, |i| i);
        let v = samples(65536, |i| i >> 8);
        for matrix in [1, 2, 4, 5, 6, 7, 9] {
            let coeff = coefficients(matrix).unwrap();
            let fixed = coeff.map(|c| (c * 256.0).round() as i32);
            for w in (1usize..=65).chain([65536 * div]) {
                let n = w.div_ceil(div) * bytes;
                let (y, u, v) = (&y[..w * bytes], &u[..n], &v[..n]);
                let mut expected = vec![0; w * 3];
                let mut actual = Vec::with_capacity(1 + 3 * w * 3);
                actual.push(42);
                // 4:2:2 uses floating point at both ranges, while 4:2:0
                // has an additional full-range fixed-point path.
                for (full, integer) in [(false, false), (true, false), (true, true)] {
                    if integer && !SUB {
                        continue;
                    }
                    if integer {
                        full_row::<TEN>(&mut expected, y, u, v, fixed);
                        // SAFETY: runtime detection above and exact row lengths.
                        unsafe {
                            avx2::row::<TEN>(&mut actual, y, u, v, fixed);
                        }
                    } else {
                        float_row::<TEN, SUB>(&mut expected, y, u, v, coeff, full);
                        // SAFETY: same feature check and row lengths.
                        unsafe {
                            avx2::float::<TEN, SUB>(&mut actual, y, u, v, coeff, full);
                        }
                    }
                    assert_eq!(actual[0], 42);
                    assert_eq!(
                        expected,
                        &actual[actual.len() - 3 * w..],
                        "width {w}, matrix {matrix}, full {full}"
                    );
                }
                assert_eq!(actual.len(), 1 + (2 + usize::from(SUB)) * w * 3);
            }
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn avx2_matches_scalar_for_all_formats_and_tails() {
        compare::<false, true>();
        compare::<true, true>();
        compare::<false, false>();
        compare::<true, false>();
    }

    #[test]
    fn monochrome_uses_only_y_at_both_ranges() {
        struct Luma(Vec<u8>);
        impl Planes for Luma {
            fn row(&self, plane: usize, row: usize) -> &[u8] {
                assert_eq!((plane, row), (0, 0));
                &self.0
            }
        }
        for w in 1..=67 {
            for format in [Format::I400, Format::I400p10] {
                let mut y = Vec::new();
                let mut expected = Vec::new();
                for i in 0..w {
                    let v = (i * 73) as u8;
                    if format == Format::I400p10 {
                        y.extend_from_slice(&((u16::from(v) << 2) | 3).to_ne_bytes());
                    } else {
                        y.push(v);
                    }
                    expected.extend_from_slice(&[v; 3]);
                }
                let planes = Luma(y);
                for full_range in [false, true] {
                    let nclx = Nclx {
                        primaries: 1,
                        transfer: 13,
                        matrix: 0,
                        full_range,
                    };
                    assert_eq!(rgb(&planes, w, 1, nclx, format).unwrap(), expected);
                }
            }
        }
    }
}
