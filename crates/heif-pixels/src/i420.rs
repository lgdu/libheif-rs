// SPDX-License-Identifier: LGPL-3.0-or-later
//! Full-range matrix 6. Match the f32 evaluation and integer RGB averaging
//! in libheif 1.23.7 (rgb2yuv.cc and nclx.cc), including partial edge blocks.
use crate::{MAX_PIXELS, PixelError};

#[cfg(target_arch = "x86_64")]
mod avx2;

const KR: f32 = 0.299;
const KB: f32 = 0.114;
const KG: f32 = 1.0 - KR - KB;
const Y: [f32; 3] = [KR, KG, KB];
const U: [f32; 3] = [-KR / (1.0 - KB) / 2.0, -KG / (1.0 - KB) / 2.0, 0.5];
const V: [f32; 3] = [0.5, -KG / (1.0 - KR) / 2.0, -KB / (1.0 - KR) / 2.0];

/// I420 with luma stride and storage height rounded up to even dimensions.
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
    if width == 0 || height == 0 || width.checked_mul(height).ok_or(PixelError::Limit)? > MAX_PIXELS
    {
        return Err(PixelError::Limit);
    }
    let (w, h) = (width as usize, height as usize);
    if rgb.len() != w * h * 3 {
        return Err(PixelError::Layout);
    }
    let stride = w.next_multiple_of(2);
    let luma = stride * h.next_multiple_of(2);
    let size = luma + luma / 2;
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(size)
        .map_err(|_| PixelError::Limit)?;
    bytes.resize(size, 0);
    let (y, uv) = bytes.split_at_mut(luma);
    let (u, v) = uv.split_at_mut(luma / 4);
    #[cfg(target_arch = "x86_64")]
    let simd = std::is_x86_feature_detected!("avx2");
    for (pair, rows) in rgb.chunks(w * 6).enumerate() {
        let (a, rest) = rows.split_at(w * 3);
        let b = if rest.is_empty() { a } else { rest };
        let (top, bottom) = y[pair * stride * 2..][..stride * 2].split_at_mut(stride);
        let offset = pair * (stride / 2);
        let cb = &mut u[offset..offset + stride / 2];
        let cr = &mut v[offset..offset + stride / 2];
        #[cfg(target_arch = "x86_64")]
        let start = if simd {
            // SAFETY: runtime feature detection and two complete RGB rows.
            // Each Y row has at least w bytes and each chroma row ceil(w/2).
            unsafe { avx2::rows(a, b, top, bottom, cb, cr) }
        } else {
            0
        };
        #[cfg(not(target_arch = "x86_64"))]
        let start = 0;
        scalar(
            &a[start * 3..],
            &b[start * 3..],
            &mut top[start..],
            &mut bottom[start..],
            &mut cb[start / 2..],
            &mut cr[start / 2..],
        );
    }
    Ok(I420 { bytes })
}

#[inline]
fn dot(pixel: &[u8], k: [f32; 3], bias: f32) -> u8 {
    (pixel[0] as f32 * k[0] + pixel[1] as f32 * k[1] + pixel[2] as f32 * k[2] + bias + 0.5) as u8
}

fn scalar(a: &[u8], b: &[u8], top: &mut [u8], bottom: &mut [u8], cb: &mut [u8], cr: &mut [u8]) {
    for (i, (p, q)) in a.chunks_exact(3).zip(b.chunks_exact(3)).enumerate() {
        top[i] = dot(p, Y, 0.);
        bottom[i] = dot(q, Y, 0.);
    }
    for (i, (p, q)) in a.chunks(6).zip(b.chunks(6)).enumerate() {
        // Replicate a missing column or row before dividing by four.
        let step = p.len() - 3;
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
                scalar(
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
