// SPDX-License-Identifier: LGPL-3.0-or-later
//! Input layouts shared by the native encoder bridges.
use crate::{Format, MAX_PIXELS, Nclx, PixelError, i420::extend_plane};
use std::borrow::Cow;

/// Encoding policy for native 4:2:0 samples.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EncodeMode {
    /// Quality from 0 to 100 inclusive.
    Lossy(u8),
    /// Preserve every input sample, including the low bits of 10-bit inputs.
    Lossless,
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

fn buffer(size: usize) -> Result<Vec<u8>, PixelError> {
    let mut data = Vec::new();
    data.try_reserve_exact(size)
        .map_err(|_| PixelError::Limit)?;
    #[cfg(all(feature = "prefault", target_os = "linux", target_arch = "x86_64"))]
    crate::populate_pages(&mut data.spare_capacity_mut()[..size]);
    data.resize(size, 0);
    Ok(data)
}

/// Validate tightly packed Y/U/V and return the codec layout. Borrow when
/// possible. The C bridges read 10-bit samples as aligned native-endian words.
#[doc(hidden)]
pub fn prepare_420(
    data: &[u8],
    width: u32,
    height: u32,
    format: Format,
    padded_width: u32,
    padded_height: u32,
) -> Result<Cow<'_, [u8]>, PixelError> {
    let (w, h, stride, rows) = geometry(width, height, padded_width, padded_height)?;
    let tight = (w, h) == (stride, rows);
    if !matches!(format, Format::I420 | Format::I420p10) || (!tight && (stride | rows) & 1 != 0) {
        return Err(PixelError::Layout);
    }
    let bytes = format.bytes_per_sample();
    let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
    if data.len() != (w * h + 2 * cw * ch) * bytes {
        return Err(PixelError::Layout);
    }
    // Check the high bytes in one vectorizable pass before calling either codec.
    if bytes == 2 && !valid_ten(data) {
        return Err(PixelError::Layout);
    }
    let aligned = |p: &[u8]| p.as_ptr().align_offset(2) == 0;
    if tight && (bytes == 1 || cfg!(target_endian = "little") && aligned(data)) {
        return Ok(Cow::Borrowed(data));
    }
    let mut dst = buffer(if tight {
        data.len()
    } else {
        stride * rows * 3 / 2 * bytes
    })?;
    if bytes == 2 && !aligned(&dst) {
        return Err(PixelError::Layout);
    }
    let mut input = data;
    let (uv_pitch, uv_rows) = (stride.div_ceil(2), rows.div_ceil(2));
    let mut output = dst.as_mut_slice();
    for (width, height, pitch, lines) in [
        (w, h, stride, rows),
        (cw, ch, uv_pitch, uv_rows),
        (cw, ch, uv_pitch, uv_rows),
    ] {
        let (source, rest) = input.split_at(width * height * bytes);
        input = rest;
        let (plane, rest) = output.split_at_mut(pitch * lines * bytes);
        output = rest;
        for (src, row) in source
            .chunks_exact(width * bytes)
            .zip(plane.chunks_exact_mut(pitch * bytes))
        {
            row[..src.len()].copy_from_slice(src);
            for edge in row[src.len()..].chunks_exact_mut(bytes) {
                edge.copy_from_slice(&src[src.len() - bytes..]);
            }
        }
        let end = pitch * height * bytes;
        let (visible, pad) = plane.split_at_mut(end);
        for row in pad.chunks_exact_mut(pitch * bytes) {
            row.copy_from_slice(&visible[end - pitch * bytes..]);
        }
    }
    if cfg!(target_endian = "big") && bytes == 2 {
        for word in dst.chunks_exact_mut(2) {
            word.swap(0, 1);
        }
    }
    Ok(Cow::Owned(dst))
}

fn valid_ten(data: &[u8]) -> bool {
    #[cfg(target_arch = "x86_64")]
    if std::is_x86_feature_detected!("avx2") {
        // SAFETY: the processor supports AVX2 and the length is even.
        return unsafe { crate::i420::avx2::valid_ten(data) };
    }
    data.chunks_exact(2).all(|pair| pair[1] <= 3)
}

/// Replicate only the final column and row of Y for an even HEVC frame.
/// The chroma planes already have the correct rounded-up dimensions.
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
    let mut dst = Vec::new();
    let len = stride * rows * b;
    dst.try_reserve_exact(len).map_err(|_| PixelError::Limit)?;
    #[cfg(all(feature = "prefault", target_os = "linux", target_arch = "x86_64"))]
    crate::populate_pages(&mut dst.spare_capacity_mut()[..len]);
    if stride == w {
        dst.extend_from_slice(src);
    } else {
        for row in src.chunks_exact(w * b) {
            dst.extend_from_slice(row);
            dst.extend_from_slice(&row[row.len() - b..]);
        }
    }
    if h < rows {
        dst.extend_from_within(dst.len() - stride * b..);
    }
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
    let (w, h, stride, rows) = geometry(width, height, padded_width, padded_height)?;
    if rgb.len() != w * h * 3 {
        return Err(PixelError::Layout);
    }
    let mut dst = buffer(stride * rows * 3)?;
    let (g, br) = dst.split_at_mut(stride * rows);
    let (b, r) = br.split_at_mut(stride * rows);
    #[cfg(target_arch = "x86_64")]
    let simd = std::is_x86_feature_detected!("avx2");
    for (y, row) in rgb.chunks_exact(w * 3).enumerate() {
        let begin = y * stride;
        let red = &mut r[begin..begin + w];
        let green = &mut g[begin..begin + w];
        let blue = &mut b[begin..begin + w];
        #[cfg(target_arch = "x86_64")]
        let start = if simd {
            // SAFETY: runtime AVX2 detection and three w-byte destinations.
            unsafe { crate::i420::avx2::split(row, red, green, blue) }
        } else {
            0
        };
        #[cfg(not(target_arch = "x86_64"))]
        let start = 0;
        for x in start..w {
            red[x] = row[3 * x];
            green[x] = row[3 * x + 1];
            blue[x] = row[3 * x + 2];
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
            for pos in (1..data.len()).step_by(2) {
                data[pos] = 4;
                assert!(!valid_ten(&data));
                data[pos] = 3;
            }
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
