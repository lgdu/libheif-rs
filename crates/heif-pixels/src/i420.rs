// SPDX-License-Identifier: LGPL-3.0-or-later
//! Full-range matrix 6. Match the f32 evaluation and integer RGB averaging
//! in libheif 1.23.7 (rgb2yuv.cc and nclx.cc), including partial edge blocks.
use crate::{MAX_PIXELS, PixelError};

#[cfg(target_arch = "x86_64")]
pub(crate) mod avx2;

const KR: f32 = 0.299;
const KB: f32 = 0.114;
const KG: f32 = 1.0 - KR - KB;
pub(super) const Y: [f32; 3] = [KR, KG, KB];
pub(super) const U: [f32; 3] = [-KR / (1.0 - KB) / 2.0, -KG / (1.0 - KB) / 2.0, 0.5];
pub(super) const V: [f32; 3] = [0.5, -KG / (1.0 - KR) / 2.0, -KB / (1.0 - KR) / 2.0];

/// I420 with even luma stride and storage height.
/// U and V each have half the storage width and half the storage height.
pub struct I420 {
    bytes: Vec<u8>,
}

impl I420 {
    /// Transfer the complete padded allocation to a native codec adapter.
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }
}

/// Kernel used for wide blocks. Short row tails always use scalar arithmetic.
pub fn i420_kernel() -> &'static str {
    #[cfg(target_arch = "x86_64")]
    if std::is_x86_feature_detected!("avx2") {
        return "avx2";
    }
    "scalar"
}

/// Convert a tightly packed RGB8 image to the native encoder's input layout.
pub fn rgb_to_i420(rgb: &[u8], width: u32, height: u32) -> Result<I420, PixelError> {
    tight::<3>(rgb, width, height)
}

/// Convert an even-sized RGB8 tile starting at the first byte of `rgb`.
/// `source_stride` is the distance in bytes between successive row starts.
/// The last row needs only the visible pixels. Ignore any trailing bytes.
#[doc(hidden)]
pub fn rgb_to_i420_strided(
    rgb: &[u8],
    width: u32,
    height: u32,
    source_stride: usize,
) -> Result<I420, PixelError> {
    convert::<3>(
        rgb,
        width,
        height,
        width,
        height,
        false,
        Some(source_stride),
    )
}

/// Convert packed RGBA8 directly, leaving opacity to the auxiliary encoder.
#[doc(hidden)]
pub fn rgba_to_i420(rgba: &[u8], width: u32, height: u32) -> Result<I420, PixelError> {
    tight::<4>(rgba, width, height)
}

fn tight<const BPP: usize>(rgb: &[u8], width: u32, height: u32) -> Result<I420, PixelError> {
    let even = |n: u32| n.checked_next_multiple_of(2).ok_or(PixelError::Limit);
    convert::<BPP>(rgb, width, height, even(width)?, even(height)?, false, None)
}

/// Convert directly into a larger even I420 surface. Replicate the last
/// visible sample and row of each plane to fill the entire storage area.
pub fn rgb_to_i420_padded(
    rgb: &[u8],
    width: u32,
    height: u32,
    stride: u32,
    rows: u32,
) -> Result<I420, PixelError> {
    convert::<3>(rgb, width, height, stride, rows, true, None)
}

/// As [`rgb_to_i420_padded`], skipping the opacity byte of each RGBA8 pixel.
#[doc(hidden)]
pub fn rgba_to_i420_padded(
    rgba: &[u8],
    width: u32,
    height: u32,
    stride: u32,
    rows: u32,
) -> Result<I420, PixelError> {
    convert::<4>(rgba, width, height, stride, rows, true, None)
}

fn convert<const BPP: usize>(
    rgb: &[u8],
    width: u32,
    height: u32,
    stride: u32,
    rows: u32,
    extend: bool,
    source_stride: Option<usize>,
) -> Result<I420, PixelError> {
    if width == 0 || height == 0 || stride.checked_mul(rows).ok_or(PixelError::Limit)? > MAX_PIXELS
    {
        return Err(PixelError::Limit);
    }
    if stride < width || rows < height || stride % 2 != 0 || rows % 2 != 0 {
        return Err(PixelError::Layout);
    }
    let (w, h) = (width as usize, height as usize);
    let row_bytes = w * BPP;
    let pitch = source_stride.unwrap_or(row_bytes);
    let required = (h - 1)
        .checked_mul(pitch)
        .and_then(|n| n.checked_add(row_bytes))
        .ok_or(PixelError::Limit)?;
    if pitch < row_bytes
        || rgb.len() < required
        || (source_stride.is_none() && rgb.len() != required)
    {
        return Err(PixelError::Layout);
    }
    let stride = stride as usize;
    let luma = stride * rows as usize;
    let size = luma + luma / 2;
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(size)
        .map_err(|_| PixelError::Limit)?;
    #[cfg(all(feature = "prefault", target_os = "linux", target_arch = "x86_64"))]
    if BPP == 4 {
        crate::populate_pages(&mut bytes.spare_capacity_mut()[..size]);
    }
    bytes.resize(size, 0);
    let (y, uv) = bytes.split_at_mut(luma);
    let (u, v) = uv.split_at_mut(luma / 4);
    #[cfg(target_arch = "x86_64")]
    let simd = std::is_x86_feature_detected!("avx2");
    let row = |i: usize| &rgb[i * pitch..][..row_bytes];
    for pair in 0..h.div_ceil(2) {
        let a = row(pair * 2);
        let b = row((pair * 2 + 1).min(h - 1));
        let (top, bottom) = y[pair * stride * 2..][..stride * 2].split_at_mut(stride);
        let offset = pair * (stride / 2);
        let cb = &mut u[offset..offset + stride / 2];
        let cr = &mut v[offset..offset + stride / 2];
        #[cfg(target_arch = "x86_64")]
        let start = if simd {
            // SAFETY: AVX2 was detected and both packed rows contain w pixels.
            // Each Y row has at least w bytes and each chroma row ceil(w/2).
            unsafe { avx2::rows::<BPP>(a, b, top, bottom, cb, cr) }
        } else {
            0
        };
        #[cfg(not(target_arch = "x86_64"))]
        let start = 0;
        scalar::<BPP>(
            &a[start * BPP..],
            &b[start * BPP..],
            &mut top[start..],
            &mut bottom[start..],
            &mut cb[start / 2..],
            &mut cr[start / 2..],
        );
    }
    if extend {
        extend_plane(y, stride, w, h);
        for plane in [u, v] {
            extend_plane(plane, stride / 2, w.div_ceil(2), h.div_ceil(2));
        }
    }
    Ok(I420 { bytes })
}

pub(crate) fn extend_plane(data: &mut [u8], stride: usize, width: usize, height: usize) {
    let (visible, padding) = data.split_at_mut(stride * height);
    if width < stride {
        for row in visible.chunks_exact_mut(stride) {
            let last = row[width - 1];
            row[width..].fill(last);
        }
    }
    let last = &visible[visible.len() - stride..];
    for row in padding.chunks_exact_mut(stride) {
        row.copy_from_slice(last);
    }
}

#[inline]
fn dot(pixel: &[u8], k: [f32; 3], bias: f32) -> u8 {
    (pixel[0] as f32 * k[0] + pixel[1] as f32 * k[1] + pixel[2] as f32 * k[2] + bias + 0.5) as u8
}

/// Full-range 4:4:4 for AVIF grids whose visible canvas cannot use
/// subsampling. The fourth input byte, if any, is independent coverage.
#[doc(hidden)]
pub fn packed_to_i444(
    pixels: &[u8],
    width: u32,
    height: u32,
    rgba: bool,
) -> Result<Vec<u8>, PixelError> {
    let count = width
        .checked_mul(height)
        .filter(|&n| n > 0 && n <= MAX_PIXELS)
        .ok_or(PixelError::Limit)? as usize;
    let step = if rgba { 4 } else { 3 };
    if pixels.len() != count * step {
        return Err(PixelError::Layout);
    }
    let mut bytes = crate::reserve_pixels(count * 3)?;
    bytes.resize(count * 3, 0);
    let (luma, uv) = bytes.split_at_mut(count);
    let (cb, cr) = uv.split_at_mut(count);
    for (i, pixel) in pixels.chunks_exact(step).enumerate() {
        luma[i] = dot(pixel, Y, 0.);
        cb[i] = dot(pixel, U, 128.);
        cr[i] = dot(pixel, V, 128.);
    }
    Ok(bytes)
}

fn scalar<const BPP: usize>(
    a: &[u8],
    b: &[u8],
    top: &mut [u8],
    bottom: &mut [u8],
    cb: &mut [u8],
    cr: &mut [u8],
) {
    for (i, (p, q)) in a.chunks_exact(BPP).zip(b.chunks_exact(BPP)).enumerate() {
        top[i] = dot(p, Y, 0.);
        bottom[i] = dot(q, Y, 0.);
    }
    for (i, (p, q)) in a.chunks(2 * BPP).zip(b.chunks(2 * BPP)).enumerate() {
        // Replicate a missing column or row before dividing by four.
        let step = p.len() - BPP;
        let avg: [u8; 3] = std::array::from_fn(|c| {
            ((p[c] as u16 + p[c + step] as u16 + q[c] as u16 + q[c + step] as u16) / 4) as u8
        });
        cb[i] = dot(&avg, U, 128.);
        cr[i] = dot(&avg, V, 128.);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn i444_primary_colors_and_coverage() {
        let src = [255, 0, 0, 0, 255, 0, 0, 0, 255];
        let bytes = packed_to_i444(&src, 3, 1, false).unwrap();
        assert_eq!(bytes, [76, 150, 29, 85, 44, 255, 255, 21, 107]);
        let rgba = [255, 0, 0, 0, 0, 255, 0, 127, 0, 0, 255, 255];
        assert_eq!(bytes, packed_to_i444(&rgba, 3, 1, true).unwrap());
        assert!(packed_to_i444(&rgba, 3, 1, false).is_err());
        assert!(packed_to_i444(&src, u32::MAX, u32::MAX, true).is_err());
    }

    #[test]
    fn primary_colors_and_edge_replication() {
        let rgb = [255, 0, 0, 0, 255, 0, 0, 0, 255];
        let img = rgb_to_i420(&rgb, 3, 1).unwrap();
        assert_eq!(&img.as_bytes()[..3], &[76, 150, 29]);
        assert_eq!(&img.as_bytes()[8..], &[65, 255, 138, 107]);
        assert!(rgb_to_i420(&rgb, 3, 2).is_err());
        assert!(rgb_to_i420(&[], 0, 1).is_err());
        assert!(rgb_to_i420(&[], u32::MAX, 2).is_err());
    }

    #[test]
    fn strided_rgb_tiles_match_packed_pixels() {
        for w in [2, 14, 16, 18, 64, 66, 130] {
            let h = 6;
            let row = w * 3;
            for pitch in [row, row + 5, row * 2] {
                let len = (h - 1) * pitch + row;
                let data: Vec<u8> = (0..len + 19).map(|i| (i * 73 + i / 13) as u8).collect();
                let tile = &data[7..];
                let packed: Vec<_> = tile[..len]
                    .chunks(pitch)
                    .flat_map(|line| &line[..row])
                    .copied()
                    .collect();
                let expected = rgb_to_i420(&packed, w as u32, h as u32).unwrap();
                let convert = |src: &[u8]| rgb_to_i420_strided(src, w as u32, h as u32, pitch);
                for src in [&tile[..len], tile] {
                    assert_eq!(convert(src).unwrap().as_bytes(), expected.as_bytes());
                }
                assert!(convert(&tile[..len - 1]).is_err());
            }
        }
    }

    #[test]
    fn strided_rgb_rejects_bad_dimensions_and_pitch() {
        for (w, h, pitch) in [
            (0, 2, 6),
            (2, 0, 6),
            (1, 2, 6),
            (2, 1, 6),
            (2, 2, 5),
            (2, 2, usize::MAX),
            (2, 4, usize::MAX / 2),
        ] {
            assert!(rgb_to_i420_strided(&[0; 24], w, h, pitch).is_err());
        }
        assert!(rgb_to_i420(&[0; 13], 2, 2).is_err());
        assert!(rgb_to_i420_padded(&[0; 13], 2, 2, 4, 4).is_err());
    }

    #[test]
    fn padded_planes_repeat_only_visible_edges() {
        for (w, h) in [(1, 1), (2, 3), (5, 4), (31, 33), (65, 63)] {
            let input: Vec<_> = (0..3 * w * h).map(|i| (i * 17 + i / 9) as u8).collect();
            let img = rgb_to_i420_padded(&input, w, h, 68, 64).unwrap();
            let plain = rgb_to_i420(&input, w, h).unwrap();
            let mut src = plain.as_bytes();
            let mut dst = img.as_bytes();
            for scale in [1, 2, 2] {
                let stride = w.next_multiple_of(2) / scale;
                let rows = h.next_multiple_of(2) / scale;
                let (p, tail) = src.split_at((stride * rows) as usize);
                src = tail;
                for y in 0..64 / scale {
                    for x in 0..68 / scale {
                        let index = y.min((h - 1) / scale) * stride + x.min((w - 1) / scale);
                        assert_eq!(dst[0], p[index as usize]);
                        dst = &dst[1..];
                    }
                }
            }
            assert!(dst.is_empty() && src.is_empty());
        }
        for (stride, rows) in [(0, 4), (4, 2), (3, 4), (4, 5), (u32::MAX - 1, 2)] {
            assert!(rgb_to_i420_padded(&[0; 27], 3, 3, stride, rows).is_err());
        }
    }

    #[test]
    fn rgba_matches_packed_rgb_with_odd_rows_padding_and_unaligned_tails() {
        use crate::encode::{rgb_to_gbr, rgba_to_alpha, rgba_to_gbr};
        for w in 1u32..=67 {
            for h in [1, 2, 5, 6] {
                // Offset the start and vary all four channels independently.
                let bytes: Vec<u8> = (0..=w * h * 4)
                    .map(|i| (i * 73 + i * i / 11) as u8)
                    .collect();
                let rgba = &bytes[1..];
                let rgb: Vec<_> = rgba
                    .chunks_exact(4)
                    .flat_map(|p| &p[..3])
                    .copied()
                    .collect();
                let alpha = rgba_to_alpha(rgba, w, h).unwrap();
                assert!(alpha.iter().eq(rgba.iter().skip(3).step_by(4)));
                let tight = rgba_to_i420(rgba, w, h).unwrap();
                assert_eq!(
                    tight.as_bytes(),
                    rgb_to_i420(&rgb, w, h).unwrap().as_bytes()
                );
                let padded = rgba_to_i420_padded(rgba, w, h, 70, 8).unwrap();
                let expected = rgb_to_i420_padded(&rgb, w, h, 70, 8).unwrap();
                assert_eq!(padded.as_bytes(), expected.as_bytes());
                for (stride, rows) in [(w, h), (70, 8)] {
                    let got = rgba_to_gbr(rgba, w, h, stride, rows).unwrap();
                    let want = rgb_to_gbr(&rgb, w, h, stride, rows).unwrap();
                    assert_eq!(got, want);
                }
            }
        }
    }

    #[test]
    fn rgba_requires_exact_length_and_bounded_storage() {
        use crate::encode::{rgba_to_alpha, rgba_to_gbr};
        for (n, w, h) in [(3, 1, 1), (5, 1, 1), (0, 0, 1), (4, u32::MAX, 2)] {
            let rgba = &[0; 5][..n];
            assert!(rgba_to_alpha(rgba, w, h).is_err());
            assert!(rgba_to_i420(rgba, w, h).is_err());
            assert!(rgba_to_i420_padded(rgba, w, h, 2, 2).is_err());
            assert!(rgba_to_gbr(rgba, w, h, w, h).is_err());
        }
        assert!(rgba_to_i420_padded(&[1; 4], 1, 1, 3, 2).is_err());
        assert!(rgba_to_gbr(&[1; 4], 1, 1, 1, 0).is_err());
    }

    #[test]
    fn match_scalar_across_row_and_vector_boundaries() {
        let mut seed = 143u32;
        for w in 1usize..=131 {
            let rgb: Vec<u8> = (0..w * 3 * 5)
                .map(|_| {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    (seed >> 24) as u8
                })
                .collect();
            let got = rgb_to_i420(&rgb, w as u32, 5).unwrap();
            let stride = w.next_multiple_of(2);
            let mut expected = vec![0; stride * 9];
            let (y, uv) = expected.split_at_mut(6 * stride);
            let (u, v) = uv.split_at_mut(3 * stride / 2);
            for (i, rows) in rgb.chunks(w * 6).enumerate() {
                let (a, b) = rows.split_at(w * 3);
                let (p, q) = y[2 * i * stride..].split_at_mut(stride);
                scalar::<3>(
                    a,
                    if b.is_empty() { a } else { b },
                    p,
                    q,
                    &mut u[i * stride / 2..],
                    &mut v[i * stride / 2..],
                );
            }
            assert_eq!(got.as_bytes(), expected, "width {w}");
        }
    }
}
