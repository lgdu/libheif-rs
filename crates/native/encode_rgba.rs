// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{
    AlphaOptions, EncodeError, EncodeMode, Format, MAX_PIXELS, PlanarImage, encoder, native::Timing,
};
use heif_core::{GridTransform, ItemError, mux_alpha, mux_image_with_transforms};

/// Encode packed RGBA8 as a color picture plus an 8-bit monochrome auxiliary
/// picture. The same quality or lossless setting applies to both. A lossy
/// alpha plane may change even fully transparent or opaque values.
///
/// Match libheif's separate alpha encoder. Color uses one thread. AVIF
/// alpha inherits that budget, while HEIC alpha uses x265's automatic
/// thread settings. Use [`encode_rgba_with_threads`] to bound both passes.
///
/// Set `premultiplied` only if RGB has already been multiplied by alpha.
/// The flag is stored in the file without changing the input samples.
pub fn encode_rgba(
    rgba: &[u8],
    width: u32,
    height: u32,
    mode: EncodeMode,
    premultiplied: bool,
) -> Result<Vec<u8>, EncodeError> {
    encode_rgba_with_options(
        rgba,
        width,
        height,
        AlphaOptions {
            premultiplied,
            ..AlphaOptions::new(mode)
        },
    )
}

/// Like [`encode_rgba`] with a budget of 1 to 64 threads for each of the
/// two sequential passes. Explicit HEIC thread settings may change the
/// alpha bitstream because x265 can disable wavefront parallel processing.
pub fn encode_rgba_with_threads(
    rgba: &[u8],
    width: u32,
    height: u32,
    mode: EncodeMode,
    premultiplied: bool,
    threads: u32,
) -> Result<Vec<u8>, EncodeError> {
    encode_rgba_with_options(
        rgba,
        width,
        height,
        AlphaOptions {
            premultiplied,
            threads: Some(threads),
            ..AlphaOptions::new(mode)
        },
    )
}

/// Encode packed RGBA8 with independent color and coverage quality.
/// In particular, set `options.alpha` to [`EncodeMode::Lossless`] to keep
/// exact coverage while compressing color. The premultiplication flag
/// describes the input; it never requests a pixel conversion.
pub fn encode_rgba_with_options(
    rgba: &[u8],
    width: u32,
    height: u32,
    options: AlphaOptions,
) -> Result<Vec<u8>, EncodeError> {
    run(rgba, width, height, options, None)
}

fn validate(width: u32, height: u32, options: AlphaOptions) -> Result<usize, EncodeError> {
    use EncodeError::*;
    if options.threads.is_some_and(|n| !(1..=64).contains(&n)) {
        return Err(Invalid("thread count"));
    }
    if width == 0 || height == 0 {
        return Err(Invalid("dimensions"));
    }
    if width > 65535 || height > 65535 || width * height > MAX_PIXELS {
        return Err(Limit);
    }
    if matches!(options.color, EncodeMode::Lossy(101..))
        || matches!(options.alpha, EncodeMode::Lossy(101..))
    {
        return Err(Invalid("quality"));
    }
    Ok((width * height) as usize)
}

/// Encode a full-range 1/13/6 planar image and one equally sized alpha
/// plane. Use one byte per 8-bit coverage sample, or one little-endian
/// word per 10/12-bit sample. Coverage uses the same depth as color.
/// The samples and the original input buffers remain unchanged.
pub fn encode_planar_with_alpha(
    color: &PlanarImage,
    alpha: &[u8],
    options: AlphaOptions,
) -> Result<Vec<u8>, EncodeError> {
    run_planar(color, alpha, options, None)
}

/// Like [`encode_planar_with_alpha`] with an independent alpha depth of
/// 8, 10 or 12 bits. Store 8-bit samples as bytes and higher precisions as
/// little-endian words. This preserves the supplied alpha precision and
/// records the association flag without changing the colour samples.
pub fn encode_planar_with_alpha_depth(
    color: &PlanarImage,
    alpha: &[u8],
    alpha_bit_depth: u8,
    options: AlphaOptions,
) -> Result<Vec<u8>, EncodeError> {
    planar(color, alpha, alpha_bit_depth, options, &[], None)
}

pub fn run_planar(
    color: &PlanarImage,
    alpha: &[u8],
    options: AlphaOptions,
    timing: Option<&mut Timing>,
) -> Result<Vec<u8>, EncodeError> {
    planar(color, alpha, color.format.bit_depth(), options, &[], timing)
}

pub(super) fn alpha_format(
    alpha: &[u8],
    count: usize,
    alpha_bit_depth: u8,
) -> Result<Format, EncodeError> {
    use EncodeError::Invalid;
    let format = match alpha_bit_depth {
        8 => Format::I400,
        10 => Format::I400p10,
        12 => Format::I400p12,
        _ => return Err(Invalid("alpha depth")),
    };
    if alpha.len() != count * format.bytes_per_sample()
        || (format == Format::I400p10 && !heif_pixels::valid_ten(alpha))
        || (format == Format::I400p12 && !heif_pixels::valid_twelve(alpha))
    {
        return Err(Invalid("alpha samples"));
    }
    Ok(format)
}

fn planar(
    color: &PlanarImage,
    alpha: &[u8],
    alpha_bit_depth: u8,
    options: AlphaOptions,
    transforms: &[GridTransform],
    mut timing: Option<&mut Timing>,
) -> Result<Vec<u8>, EncodeError> {
    use EncodeError::Invalid;
    if color.source_color != heif_pixels::ENCODE_COLOR {
        return Err(Invalid("expected full-range NCLX 1/13/6"));
    }
    let (w, h) = (color.width, color.height);
    let count = validate(w, h, options)?;
    let format = alpha_format(alpha, count, alpha_bit_depth)?;
    let encoded = encoder::run_planar(
        &color.bytes,
        w,
        h,
        color.format,
        options.color,
        options.threads.unwrap_or(1),
        timing.as_deref_mut(),
    )?;
    let mask = encoder::encode_alpha(alpha, w, h, format, options, timing)?;
    combine(&encoded, &mask, options.premultiplied, transforms)
}

pub fn run(
    rgba: &[u8],
    width: u32,
    height: u32,
    options: AlphaOptions,
    timing: Option<&mut Timing>,
) -> Result<Vec<u8>, EncodeError> {
    rgba_impl(rgba, width, height, options, &[], timing)
}

fn rgba_impl(
    rgba: &[u8],
    width: u32,
    height: u32,
    options: AlphaOptions,
    transforms: &[GridTransform],
    mut timing: Option<&mut Timing>,
) -> Result<Vec<u8>, EncodeError> {
    use EncodeError::*;
    let count = validate(width, height, options)?;
    if rgba.len() != count * 4 {
        return Err(Invalid("RGBA8 buffer length"));
    }

    // Convert directly from RGBA, then materialize coverage only after
    // the encoder has released the color planes.
    let color = encoder::encode_rgba_color(rgba, width, height, options, timing.as_deref_mut())?;
    let samples = heif_pixels::rgba_to_alpha(rgba, width, height).map_err(|_| Limit)?;
    let alpha = encoder::encode_alpha(&samples, width, height, Format::I400, options, timing)?;
    drop(samples);
    combine(&color, &alpha, options.premultiplied, transforms)
}

fn combine(
    color: &[u8],
    alpha: &[u8],
    premultiplied: bool,
    transforms: &[GridTransform],
) -> Result<Vec<u8>, EncodeError> {
    if !transforms.is_empty() {
        return mux_image_with_transforms(color, Some(alpha), premultiplied, transforms)
            .map_err(transform_error);
    }
    use EncodeError::*;
    mux_alpha(color, alpha, premultiplied).map_err(|err| match err {
        ItemError::Limit => Limit,
        _ => Packet,
    })
}

fn transform_error(err: ItemError) -> EncodeError {
    match err {
        ItemError::Limit => EncodeError::Limit,
        ItemError::Invalid(msg) | ItemError::Unsupported(msg) => EncodeError::Invalid(msg),
        _ => EncodeError::Packet,
    }
}

fn attach(file: Vec<u8>, transforms: &[GridTransform]) -> Result<Vec<u8>, EncodeError> {
    if transforms.is_empty() {
        return Ok(file);
    }
    mux_image_with_transforms(&file, None, false, transforms).map_err(transform_error)
}

/// Encode RGB8 with an Exif orientation value (1–8). This writes HEIF
/// transformation properties, leaving the input samples in storage order.
/// No Exif metadata item is generated.
pub fn encode_with_orientation(
    rgb: &[u8],
    width: u32,
    height: u32,
    mode: EncodeMode,
    orientation: u8,
) -> Result<Vec<u8>, EncodeError> {
    let ops = GridTransform::from_exif_orientation(orientation).map_err(transform_error)?;
    encode_with_transforms(rgb, width, height, mode, ops)
}

/// Encode RGB8 and attach an ordered aperture, rotation and/or mirror.
/// A crop is relative to the displayed rectangle after preceding operations.
pub fn encode_with_transforms(
    rgb: &[u8],
    width: u32,
    height: u32,
    mode: EncodeMode,
    transforms: &[GridTransform],
) -> Result<Vec<u8>, EncodeError> {
    let file = match mode {
        EncodeMode::Lossy(q) => encoder::encode(rgb, width, height, q)?,
        EncodeMode::Lossless => encoder::encode_lossless(rgb, width, height)?,
    };
    attach(file, transforms)
}

/// Like [crate::encode_planar], with ordered HEIF transformations.
/// Use [GridTransform::from_exif_orientation] for Exif values 1–8.
pub fn encode_planar_with_transforms(
    image: &PlanarImage,
    mode: EncodeMode,
    transforms: &[GridTransform],
) -> Result<Vec<u8>, EncodeError> {
    attach(encoder::encode_planar(image, mode)?, transforms)
}

/// Encode RGBA8 with the same ordered operations on colour and alpha.
/// As with [encode_rgba_with_options], the association flag describes the input.
pub fn encode_rgba_with_transforms(
    rgba: &[u8],
    width: u32,
    height: u32,
    options: AlphaOptions,
    transforms: &[GridTransform],
) -> Result<Vec<u8>, EncodeError> {
    rgba_impl(rgba, width, height, options, transforms, None)
}

/// Like [encode_planar_with_alpha_depth], with ordered transformations
/// shared by both items. The mask retains its own sample depth.
pub fn encode_planar_with_alpha_and_transforms(
    color: &PlanarImage,
    alpha: &[u8],
    alpha_bit_depth: u8,
    options: AlphaOptions,
    transforms: &[GridTransform],
) -> Result<Vec<u8>, EncodeError> {
    planar(color, alpha, alpha_bit_depth, options, transforms, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{decode_rgba, decode_rgba_with_threads, encode_lossless};

    #[test]
    fn rejects_bad_rgba_before_encoding() {
        for (width, height, q) in [(0, 1, 80), (1, 1, 101), (2, 1, 80), (u32::MAX, 2, 80)] {
            assert!(encode_rgba(&[1; 4], width, height, EncodeMode::Lossy(q), false).is_err());
        }
        for n in [0, 65] {
            assert!(decode_rgba_with_threads(&[], n).is_err());
            assert_eq!(
                encode_rgba_with_threads(&[0; 4], 1, 1, EncodeMode::Lossless, false, n),
                Err(EncodeError::Invalid("thread count"))
            );
        }
    }

    #[test]
    fn malformed_mask_and_invalid_modes_are_rejected() {
        let color = PlanarImage {
            width: 2,
            height: 1,
            source_color: heif_pixels::ENCODE_COLOR,
            format: Format::I400p10,
            bytes: vec![0, 0, 255, 3],
        };
        let mut options = AlphaOptions::new(EncodeMode::Lossless);
        for bad in [&[0, 0, 0][..], &[0, 0, 0, 4], &[0, 0, 0, 0, 0]] {
            assert_eq!(
                encode_planar_with_alpha(&color, bad, options),
                Err(EncodeError::Invalid("alpha samples"))
            );
        }
        for depth in [0, 7, 9, 11, 16, u8::MAX] {
            assert_eq!(
                encode_planar_with_alpha_depth(&color, &[0, 0], depth, options),
                Err(EncodeError::Invalid("alpha depth"))
            );
        }
        for (depth, bytes) in [(8, &[0, 0, 0, 0][..]), (12, &[0, 0]), (12, &[0, 16, 0, 0])] {
            assert_eq!(
                encode_planar_with_alpha_depth(&color, bytes, depth, options),
                Err(EncodeError::Invalid("alpha samples"))
            );
        }
        options.alpha = EncodeMode::Lossy(101);
        assert_eq!(
            encode_planar_with_alpha(&color, &color.bytes, options),
            Err(EncodeError::Invalid("quality"))
        );
        assert_eq!(
            encode_rgba_with_options(&[0; 8], 2, 1, options),
            Err(EncodeError::Invalid("quality"))
        );
        assert!(crate::decode_wide_rgba(&[], crate::WideFormat::RgbLe).is_err());
        for n in [0, 65] {
            assert!(crate::decode_planar_with_alpha_and_threads(&[], n).is_err());
            assert!(
                crate::decode_wide_rgba_with_threads(&[], crate::WideFormat::RgbaBe, n).is_err()
            );
        }
    }

    #[test]
    fn independent_alpha_is_identical_in_owned_and_borrowed_output() {
        let input: Vec<u8> = (0..65 * 67)
            .flat_map(|i| [255, 0, 0, (i * 53) as u8])
            .collect();
        let mask: Vec<_> = input.chunks_exact(4).map(|p| p[3]).collect();
        let options = AlphaOptions {
            color: EncodeMode::Lossy(52),
            alpha: EncodeMode::Lossless,
            premultiplied: false,
            threads: Some(1),
        };
        let file = encode_rgba_with_options(&input, 65, 67, options).unwrap();
        let rgba = decode_rgba(&file).unwrap();
        assert!(
            rgba.rgba
                .chunks_exact(4)
                .map(|p| p[3])
                .eq(mask.iter().copied())
        );
        let result = crate::decode_planar_with_alpha(&file).unwrap();
        assert_eq!(result.alpha, mask);
        assert!(!result.premultiplied);
        crate::with_decoded_alpha_planes(&file, |color, alpha, prem| {
            assert!(!prem);
            assert_eq!(alpha.format(), Format::I400);
            assert!(color.to_planar().unwrap().bytes == result.color.bytes);
            for y in 0..67 {
                assert_eq!(alpha.row(0, y).unwrap(), &mask[y * 65..(y + 1) * 65]);
            }
        })
        .unwrap();
    }

    #[test]
    fn explicit_rgba_budgets_keep_color_and_alpha_lossless() {
        // Three CTU columns and two rows allow WPP when a pool is active.
        let input: Vec<u8> = (0..129 * 97 * 4).map(|n| (n * 23) as u8).collect();
        for threads in [1, 2] {
            let file =
                encode_rgba_with_threads(&input, 129, 97, EncodeMode::Lossless, false, threads)
                    .unwrap();
            let decoded = decode_rgba(&file).unwrap();
            assert!(!decoded.premultiplied);
            assert!(decoded.rgba == input);
        }
    }

    #[test]
    fn opaque_and_transparent_lossless_round_trip() {
        let input: Vec<_> = (0..65 * 67)
            .flat_map(|i| [0, (i % 97) as u8, 0, (i % 159 + 97) as u8])
            .collect();
        let rgb: Vec<_> = input
            .chunks_exact(4)
            .flat_map(|p| p[..3].iter().copied())
            .collect();
        let opaque = encode_lossless(&rgb, 65, 67).unwrap();
        assert!(crate::decode_planar_with_alpha(&opaque).is_err());
        let (wide, prem) = crate::decode_wide_rgba(&opaque, crate::WideFormat::RgbaLe).unwrap();
        assert!(!prem);
        assert!(wide.bytes.chunks_exact(8).all(|p| p[6..] == [255, 3]));
        let image = decode_rgba(&opaque).unwrap();
        assert!(!image.premultiplied);
        assert!(
            image
                .rgba
                .chunks_exact(4)
                .zip(input.chunks_exact(4))
                .all(|(p, q)| p[..3] == q[..3] && p[3] == 255)
        );
        let mut data = encode_rgba(&input, 65, 67, EncodeMode::Lossless, true).unwrap();
        let image = decode_rgba_with_threads(&data, 2).unwrap();
        assert!(image.premultiplied);
        assert!(input == image.rgba);
        let pos = data.windows(4).position(|b| b == b"auxC").unwrap();
        data[pos + 8] ^= 1;
        assert!(decode_rgba(&data).is_err());
    }
}
