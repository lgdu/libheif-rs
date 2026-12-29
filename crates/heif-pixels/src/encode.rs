// SPDX-License-Identifier: LGPL-3.0-or-later
//! Input layouts shared by the native encoder bridges.
use crate::{Format, MAX_PIXELS, Nclx, PixelError, i420::extend_plane};
use std::borrow::Cow;

/// Encoding policy for native monochrome and YUV samples.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EncodeMode {
    /// Quality from 0 to 100 inclusive.
    Lossy(u8),
    /// Preserve every input sample, including the low bits of 10- and 12-bit inputs.
    Lossless,
}

/// Settings for a color picture and its single monochrome alpha auxiliary.
/// Quality is independent for each picture. The caller provides samples
/// already in the indicated premultiplication state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AlphaOptions {
    pub color: EncodeMode,
    pub alpha: EncodeMode,
    pub premultiplied: bool,
    /// None follows libheif (one color thread, automatic x265 alpha pool).
    /// Some(1..=64) bounds the two sequential passes separately.
    pub threads: Option<u32>,
}

impl AlphaOptions {
    /// Apply a common mode to unassociated color and alpha.
    pub fn new(mode: EncodeMode) -> Self {
        Self {
            color: mode,
            alpha: mode,
            premultiplied: false,
            threads: None,
        }
    }
}

/// Color description accepted by the native planar encoders.
pub const ENCODE_COLOR: Nclx = Nclx {
    primaries: 1,
    transfer: 13,
    matrix: 6,
    full_range: true,
};

fn geometry(
    w: u32,
    h: u32,
    stride: u32,
    rows: u32,
) -> Result<(usize, usize, usize, usize), PixelError> {
    if w == 0 || h == 0 || stride.checked_mul(rows).ok_or(PixelError::Limit)? > MAX_PIXELS {
        return Err(PixelError::Limit);
    }
    if stride < w || rows < h {
        return Err(PixelError::Layout);
    }
    Ok((w as usize, h as usize, stride as usize, rows as usize))
}

fn reserve(size: usize) -> Result<Vec<u8>, PixelError> {
    let mut data = Vec::new();
    data.try_reserve_exact(size)
        .map_err(|_| PixelError::Limit)?;
    #[cfg(all(feature = "prefault", target_os = "linux", target_arch = "x86_64"))]
    crate::populate_pages(&mut data.spare_capacity_mut()[..size]);
    Ok(data)
}

/// Validate tightly packed Y/U/V and return the codec layout. Borrow when
/// possible. The C bridges read 10- and 12-bit samples as aligned native-endian words.
#[doc(hidden)]
pub fn prepare_420(
    data: &[u8],
    width: u32,
    height: u32,
    format: Format,
    padded_width: u32,
    padded_height: u32,
) -> Result<Cow<'_, [u8]>, PixelError> {
    if !matches!(format, Format::I420 | Format::I420p10 | Format::I420p12) {
        return Err(PixelError::Layout);
    }
    prepare_planar(data, width, height, format, padded_width, padded_height)
}

/// Check the visible, tightly packed input. Return a borrowed slice for a
/// matching layout or replicate edges to fill the codec's storage extent.
/// The caller supplies little-endian samples, the codec reads host order.
#[doc(hidden)]
pub fn prepare_planar(
    data: &[u8],
    width: u32,
    height: u32,
    format: Format,
    padded_width: u32,
    padded_height: u32,
) -> Result<Cow<'_, [u8]>, PixelError> {
    let (w, h, stride, rows) = geometry(width, height, padded_width, padded_height)?;
    let tight = (w, h) == (stride, rows);
    let (dx, dy) = (format.chroma_divisor(), format.chroma_divisor_y());
    if !tight && (stride % dx != 0 || rows % dy != 0) {
        return Err(PixelError::Layout);
    }
    let bytes = format.bytes_per_sample();
    let chroma = format.plane_count() - 1;
    let (cw, ch) = (w.div_ceil(dx), h.div_ceil(dy));
    if data.len() != (w * h + chroma * cw * ch) * bytes {
        return Err(PixelError::Layout);
    }
    // Check the high bytes in one vectorizable pass before calling either codec.
    if (format.bit_depth() == 10 && !valid_ten(data))
        || (format.bit_depth() == 12 && !valid_twelve(data))
    {
        return Err(PixelError::Layout);
    }
    let aligned = |p: &[u8]| p.as_ptr().align_offset(2) == 0;
    if tight && (bytes == 1 || cfg!(target_endian = "little") && aligned(data)) {
        return Ok(Cow::Borrowed(data));
    }
    let (uv_pitch, uv_rows) = (stride.div_ceil(dx), rows.div_ceil(dy));
    let mut dst = reserve((stride * rows + chroma * uv_pitch * uv_rows) * bytes)?;
    if bytes == 2 && !aligned(&dst) {
        return Err(PixelError::Layout);
    }
    let mut input = data;
    let planes = [
        (w, h, stride, rows),
        (cw, ch, uv_pitch, uv_rows),
        (cw, ch, uv_pitch, uv_rows),
    ];
    for &(width, height, pitch, lines) in &planes[..format.plane_count()] {
        let (source, rest) = input.split_at(width * height * bytes);
        input = rest;
        append_plane(&mut dst, source, width, height, pitch, lines, bytes);
    }
    if cfg!(target_endian = "big") && bytes == 2 {
        for word in dst.chunks_exact_mut(2) {
            word.swap(0, 1);
        }
    }
    Ok(Cow::Owned(dst))
}

// Each byte is initialized once, including right and bottom padding.
// Keep the common single missing column out of the multi-column loop.
fn append_plane(
    dst: &mut Vec<u8>,
    src: &[u8],
    w: usize,
    h: usize,
    stride: usize,
    rows: usize,
    b: usize,
) {
    if stride == w {
        dst.extend_from_slice(src);
    } else {
        for row in src.chunks_exact(w * b) {
            dst.extend_from_slice(row);
            let edge = &row[row.len() - b..];
            if stride == w + 1 {
                dst.extend_from_slice(edge);
            } else {
                for _ in w..stride {
                    dst.extend_from_slice(edge);
                }
            }
        }
    }
    for _ in h..rows {
        dst.extend_from_within(dst.len() - stride * b..);
    }
}

/// Accept only complete little-endian words in the range 0..=1023.
#[doc(hidden)]
pub fn valid_ten(data: &[u8]) -> bool {
    valid_words::<1023>(data)
}

/// Accept only complete little-endian words in the range 0..=4095.
#[doc(hidden)]
pub fn valid_twelve(data: &[u8]) -> bool {
    valid_words::<4095>(data)
}

fn valid_words<const MAX: u16>(data: &[u8]) -> bool {
    if data.len() % 2 != 0 {
        return false;
    }
    #[cfg(target_arch = "x86_64")]
    if std::is_x86_feature_detected!("avx2") {
        // SAFETY: the processor supports AVX2 and the length is even.
        return unsafe { crate::i420::avx2::valid_words::<MAX>(data) };
    }
    data.chunks_exact(2).all(|pair| pair[1] <= (MAX >> 8) as u8)
}

/// Replicate only the final column and row of Y for an even HEVC frame.
/// Used when the chroma planes already have the rounded-up dimensions.
#[doc(hidden)]
pub fn pad_luma(
    data: &[u8],
    width: u32,
    height: u32,
    format: Format,
) -> Result<Vec<u8>, PixelError> {
    let even = |n: u32| n.checked_next_multiple_of(2).ok_or(PixelError::Limit);
    let (w, h, stride, rows) = geometry(width, height, even(width)?, even(height)?)?;
    let b = format.bytes_per_sample();
    let src = data.get(..w * h * b).ok_or(PixelError::Layout)?;
    let mut dst = reserve(stride * rows * b)?;
    append_plane(&mut dst, src, w, h, stride, rows, b);
    Ok(dst)
}

/// Split RGB8 into full-range identity-matrix G, B, R planes. Replicate
/// visible edges into any storage padding required by the codec.
#[doc(hidden)]
pub fn rgb_to_gbr(
    rgb: &[u8],
    width: u32,
    height: u32,
    padded_width: u32,
    padded_height: u32,
) -> Result<Vec<u8>, PixelError> {
    packed_to_gbr::<3>(rgb, width, height, padded_width, padded_height)
}

/// Split packed little-endian RGB10 into native-endian 4:4:4 identity
/// planes. Each 16-bit word must be in 0..=1023. Extend the last pixel
/// and row independently on each plane before feeding the codec.
#[doc(hidden)]
pub fn rgb10_to_gbr(
    rgb: &[u8],
    width: u32,
    height: u32,
    padded_width: u32,
    padded_height: u32,
) -> Result<Vec<u8>, PixelError> {
    let (w, h, stride, rows) = geometry(width, height, padded_width, padded_height)?;
    if rgb.len() != w * h * 6 || !valid_ten(rgb) {
        return Err(PixelError::Layout);
    }
    let mut data = reserve(stride * rows * 6)?;
    if data.as_ptr().align_offset(2) != 0 {
        return Err(PixelError::Layout);
    }
    for channel in [2, 4, 0] {
        for row in rgb.chunks_exact(w * 6) {
            for pixel in row.chunks_exact(6) {
                let code = u16::from_le_bytes([pixel[channel], pixel[channel + 1]]);
                data.extend_from_slice(&code.to_ne_bytes());
            }
            for _ in w..stride {
                data.extend_from_within(data.len() - 2..);
            }
        }
        for _ in h..rows {
            data.extend_from_within(data.len() - 2 * stride..);
        }
    }
    Ok(data)
}

/// Split packed RGBA8 into G, B and R planes without staging RGB triples.
#[doc(hidden)]
pub fn rgba_to_gbr(
    rgba: &[u8],
    width: u32,
    height: u32,
    padded_width: u32,
    padded_height: u32,
) -> Result<Vec<u8>, PixelError> {
    packed_to_gbr::<4>(rgba, width, height, padded_width, padded_height)
}

/// Extract full-resolution coverage without altering premultiplied samples.
#[doc(hidden)]
pub fn rgba_to_alpha(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>, PixelError> {
    let (w, h, _, _) = geometry(width, height, width, height)?;
    if rgba.len() != w * h * 4 {
        return Err(PixelError::Layout);
    }
    let mut alpha = reserve(w * h)?;
    #[cfg(target_arch = "x86_64")]
    if std::is_x86_feature_detected!("avx2") {
        // SAFETY: AVX2 detected. The entire opacity plane fits in spare capacity.
        unsafe { crate::i420::avx2::append_alpha(rgba, &mut alpha) };
    }
    let tail = &rgba[4 * alpha.len()..];
    alpha.extend(tail.chunks_exact(4).map(|pixel| pixel[3]));
    Ok(alpha)
}

fn packed_to_gbr<const BPP: usize>(
    rgb: &[u8],
    width: u32,
    height: u32,
    padded_width: u32,
    padded_height: u32,
) -> Result<Vec<u8>, PixelError> {
    let (w, h, stride, rows) = geometry(width, height, padded_width, padded_height)?;
    if rgb.len() != w * h * BPP {
        return Err(PixelError::Layout);
    }
    let mut dst = reserve(stride * rows * 3)?;
    dst.resize(stride * rows * 3, 0);
    let (g, br) = dst.split_at_mut(stride * rows);
    let (b, r) = br.split_at_mut(stride * rows);
    #[cfg(target_arch = "x86_64")]
    let simd = std::is_x86_feature_detected!("avx2");
    for (y, row) in rgb.chunks_exact(w * BPP).enumerate() {
        let begin = y * stride;
        let red = &mut r[begin..begin + w];
        let green = &mut g[begin..begin + w];
        let blue = &mut b[begin..begin + w];
        #[cfg(target_arch = "x86_64")]
        let start = if simd {
            // SAFETY: runtime AVX2 detection and three w-byte destinations.
            unsafe { crate::i420::avx2::split::<BPP>(row, red, green, blue) }
        } else {
            0
        };
        #[cfg(not(target_arch = "x86_64"))]
        let start = 0;
        for x in start..w {
            red[x] = row[BPP * x];
            green[x] = row[BPP * x + 1];
            blue[x] = row[BPP * x + 2];
        }
    }
    for plane in [g, b, r] {
        extend_plane(plane, stride, w, h);
    }
    Ok(dst)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn borrow_exact_planes_and_realign_words() {
        let data = [42; 6];
        assert!(matches!(
            prepare_420(&data, 2, 2, Format::I420, 2, 2),
            Ok(Cow::Borrowed(_))
        ));
        let mut bytes = [0u8; 13];
        let offset = 1 - bytes.as_ptr().align_offset(2);
        let src = &mut bytes[offset..offset + 12];
        src[10..].copy_from_slice(&1023u16.to_le_bytes());
        let pic = prepare_420(src, 2, 2, Format::I420p10, 2, 2).unwrap();
        assert!(matches!(pic, Cow::Owned(_)));
        assert_eq!(pic.as_ptr().align_offset(2), 0);
        assert_eq!(pic[10..], 1023u16.to_ne_bytes());
        src[11] = 4;
        assert!(matches!(
            prepare_420(src, 2, 2, Format::I420p10, 2, 2),
            Err(PixelError::Layout)
        ));
    }

    #[test]
    fn extend_odd_420_by_whole_samples() {
        let samples = [1u16, 256, 1023, 22, 299, 8, 444];
        let bytes: Vec<_> = samples.into_iter().flat_map(u16::to_le_bytes).collect();
        let pic = prepare_420(&bytes, 3, 1, Format::I420p10, 6, 2).unwrap();
        let row = [1u16, 256, 1023, 1023, 1023, 1023];
        let expected: Vec<_> = row
            .into_iter()
            .chain(row)
            .chain([22, 299, 299, 8, 444, 444])
            .flat_map(u16::to_ne_bytes)
            .collect();
        assert_eq!(pic.as_ref(), expected);
    }

    #[test]
    fn gbr_order_and_padding() {
        let pic = rgb_to_gbr(&[1, 2, 3, 4, 5, 6], 2, 1, 3, 2).unwrap();
        assert_eq!(pic, [2, 5, 5, 2, 5, 5, 3, 6, 6, 3, 6, 6, 1, 4, 4, 1, 4, 4]);
    }

    #[test]
    fn tight_odd_planes_and_luma_edges() {
        let src = [1, 2, 3, 4, 5, 6, 7];
        let packed = prepare_420(&src, 3, 1, Format::I420, 3, 1).unwrap();
        assert!(matches!(packed, Cow::Borrowed(_)));
        assert_eq!(
            pad_luma(&packed, 3, 1, Format::I420).unwrap(),
            [1, 2, 3, 3, 1, 2, 3, 3]
        );
        for n in [1, 15, 16, 17, 31, 32, 33, 255] {
            let mut data = vec![3; n * 2];
            assert!(valid_ten(&data));
            assert!(!valid_ten(&data[..data.len() - 1]));
            for pos in (1..data.len()).step_by(2) {
                data[pos] = 4;
                assert!(!valid_ten(&data));
                data[pos] = 3;
            }
        }
    }

    #[test]
    fn twelve_bit_boundaries_and_odd_chroma() {
        for n in [1, 15, 16, 17, 31, 32, 33, 255] {
            let mut data = [0xff, 0x0f].repeat(n);
            assert!(valid_twelve(&data));
            assert!(!valid_twelve(&data[1..]));
            for pos in (1..data.len()).step_by(2) {
                data[pos] = 0x10;
                assert!(!valid_twelve(&data));
                data[pos] = 0x0f;
            }
        }
        let src = [4095u16, 1024, 5, 2048, 6, 2050, 7];
        let mut bytes: Vec<_> = src.into_iter().flat_map(u16::to_le_bytes).collect();
        let packed = prepare_420(&bytes, 3, 1, Format::I420p12, 4, 2).unwrap();
        let expected: Vec<_> = [4095u16, 1024, 5, 5, 4095, 1024, 5, 5, 2048, 6, 2050, 7]
            .into_iter()
            .flat_map(u16::to_ne_bytes)
            .collect();
        assert_eq!(packed.as_ref(), expected);
        bytes[13] = 16;
        assert!(matches!(
            prepare_420(&bytes, 3, 1, Format::I420p12, 4, 2),
            Err(PixelError::Layout)
        ));
    }

    #[test]
    fn visible_planar_shapes_and_edge_samples() {
        for (fmt, count, uv_width) in [
            (Format::I400, 1, 0),
            (Format::I400p10, 1, 0),
            (Format::I400p12, 1, 0),
            (Format::I422, 3, 2),
            (Format::I422p10, 3, 2),
            (Format::I422p12, 3, 2),
            (Format::I444, 3, 3),
            (Format::I444p10, 3, 3),
            (Format::I444p12, 3, 3),
        ] {
            let mut src = Vec::new();
            let mut expected = Vec::new();
            for plane in 0..count {
                let width = if plane == 0 { 3 } else { uv_width };
                let pitch = if width == 2 { 3 } else { 6 };
                let value = |x: usize, y: usize| {
                    let v = 30 * plane + 5 * y + x;
                    v as u16
                        + match fmt.bit_depth() {
                            10 => 700,
                            12 => 4000,
                            _ => 0,
                        }
                };
                for y in 0..3 {
                    for x in 0..width {
                        src.extend_from_slice(&value(x, y).to_le_bytes()[..fmt.bytes_per_sample()]);
                    }
                }
                for y in 0..4 {
                    for x in 0..pitch {
                        let v = value(x.min(width - 1), y.min(2));
                        if fmt.bit_depth() == 8 {
                            expected.push(v as u8);
                        } else {
                            expected.extend_from_slice(&v.to_ne_bytes());
                        }
                    }
                }
            }
            let pic = prepare_planar(&src, 3, 3, fmt, 6, 4).unwrap();
            assert_eq!(pic.as_ref(), expected, "{fmt:?}");
            let packed = prepare_planar(&src, 3, 3, fmt, 3, 3).unwrap();
            if cfg!(target_endian = "little") {
                assert_eq!(packed.as_ref(), src);
                if fmt.bit_depth() == 8 || src.as_ptr().align_offset(2) == 0 {
                    assert!(matches!(packed, Cow::Borrowed(_)));
                }
            }
            assert!(prepare_planar(&src[..src.len() - 1], 3, 3, fmt, 3, 3).is_err());
            src.push(0);
            assert!(prepare_planar(&src, 3, 3, fmt, 3, 3).is_err());
        }
    }

    #[test]
    fn reject_invalid_geometry_and_layout() {
        for (w, h, stride, rows) in [
            (0, 1, 2, 2),
            (1, 0, 2, 2),
            (1, 1, 0, 2),
            (1, 1, 2, 0),
            (1, 1, u32::MAX, u32::MAX),
        ] {
            assert!(rgb_to_gbr(&[1; 3], w, h, stride, rows).is_err());
            assert!(prepare_420(&[1; 3], w, h, Format::I420, stride, rows).is_err());
        }
        assert!(prepare_420(&[1; 3], 1, 1, Format::I420, 1, 2).is_err());
        assert!(prepare_420(&[1; 3], 1, 1, Format::I444, 2, 2).is_err());
        assert!(prepare_420(&[1; 4], 1, 1, Format::I420, 2, 2).is_err());
        assert!(rgb_to_gbr(&[1; 2], 1, 1, 2, 2).is_err());
    }
}
