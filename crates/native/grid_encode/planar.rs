// SPDX-License-Identifier: LGPL-3.0-or-later
//! Grid input in native, tightly packed monochrome or YUV planes.
use super::{
    EncodedTile, GridEncodeOptions, append_rect, assemble, encode_input, layout, schedule,
};
use crate::{
    AlphaImage, AlphaOptions,
    EncodeError::{self, Invalid, Limit},
    Format, PlanarImage, PlanarInfo,
    encode_rgba::alpha_format,
    encoder::{Input, encode_alpha},
};
use heif_core::Nclx;
use heif_pixels::ENCODE_COLOR;

/// Encode a single-level Grid without converting the input samples to RGB.
///
/// Accepts 8/10/12-bit monochrome, 4:2:0, 4:2:2 or 4:4:4 with full-range
/// NCLX 1/13/6. For 10-bit 4:2:0, limited-range BT.2020 PQ (9/16/9) and
/// HLG (9/18/9) are also supported. Samples are tightly packed Y, U, V
/// (only Y for monochrome), with 10/12-bit samples in the low bits of
/// little-endian words. Each plane repeats its own edges into tile padding.
///
/// [crate::EncodeMode::Lossless] preserves all input samples. Lossy mode
/// retains bit depth and chroma sampling. For AVIF, MIAF requires even
/// canvas width for 4:2:2 and even width and height for 4:2:0. Use
/// [crate::GridEncoder::new_planar] to supply the tiles individually.
pub fn encode_grid_planar(
    image: &PlanarImage,
    options: GridEncodeOptions,
) -> Result<Vec<u8>, EncodeError> {
    encode(image, None, options, None)
}

/// Like [encode_grid_planar] with a matching grid of monochrome coverage.
/// The alpha depth can independently be 8, 10 or 12 bits and uses the
/// same tight little-endian packing. The premultiplication flag describes
/// the supplied samples. Encoding does not change their association.
/// [GridEncodeOptions::alpha] defaults to lossless. Use
/// [crate::GridEncoder::new_planar_with_alpha] to supply the tiles individually.
pub fn encode_grid_planar_with_alpha(
    image: &AlphaImage,
    options: GridEncodeOptions,
) -> Result<Vec<u8>, EncodeError> {
    encode(
        &image.color,
        Some((&image.alpha, image.alpha_bit_depth, image.premultiplied)),
        options,
        None,
    )
}

/// Encode a planar canvas as one experimental `tili` item. See
/// [encode_grid_planar] for sample packing and [crate::GridEncoder::finish_tiled]
/// for codec template restrictions.
pub fn encode_tiled_planar(
    image: &PlanarImage,
    options: GridEncodeOptions,
    fields: heif_core::TiledFields,
) -> Result<Vec<u8>, EncodeError> {
    encode(image, None, options, Some(fields))
}

/// Like [encode_tiled_planar] with a second, independently compressed
/// monochrome directory. Both directories have the same tile geometry.
/// See [encode_grid_planar_with_alpha] for sample depth and association.
pub fn encode_tiled_planar_with_alpha(
    image: &AlphaImage,
    options: GridEncodeOptions,
    fields: heif_core::TiledFields,
) -> Result<Vec<u8>, EncodeError> {
    encode(
        &image.color,
        Some((&image.alpha, image.alpha_bit_depth, image.premultiplied)),
        options,
        Some(fields),
    )
}

fn encode(
    image: &PlanarImage,
    alpha: Option<(&[u8], u8, bool)>,
    options: GridEncodeOptions,
    fields: Option<heif_core::TiledFields>,
) -> Result<Vec<u8>, EncodeError> {
    if let Some(fields) = fields {
        fields.validate().map_err(|_| Invalid("tili fields"))?;
    }
    let size = (image.width, image.height);
    let (cols, rows) = layout(image.width, image.height, options, alpha.is_some())?;
    check_canvas(size, image.format)?;
    let mask = check_pixels(image, alpha)?;
    let (w, h) = options.tile_size;
    let tiles = schedule(
        cols * rows,
        options.threads,
        options.tile_workers,
        |id, buf, threads| {
            let origin = (id as u32 % cols * w, id as u32 / cols * h);
            encode_tile(
                image,
                mask,
                origin,
                buf,
                GridEncodeOptions { threads, ..options },
            )
        },
    )?;
    let association = mask.map(|a| a.premultiplied);
    if let Some(fields) = fields {
        super::assemble_tiled(&tiles, size, association, fields)
    } else {
        assemble(&tiles, size, association)
    }
}

pub(crate) fn check_canvas((w, h): (u32, u32), format: Format) -> Result<(), EncodeError> {
    if cfg!(heif_av1)
        && (w as usize % format.chroma_divisor() != 0
            || h as usize % format.chroma_divisor_y() != 0)
    {
        return Err(Invalid("AVIF grid chroma alignment"));
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub(crate) struct Mask<'a> {
    samples: &'a [u8],
    format: Format,
    premultiplied: bool,
}

pub(crate) fn check_pixels<'a>(
    image: &PlanarImage,
    alpha: Option<(&'a [u8], u8, bool)>,
) -> Result<Option<Mask<'a>>, EncodeError> {
    let format = image.format;
    let profile = image.source_color;
    if profile != ENCODE_COLOR
        && !(format == Format::I420p10
            && matches!(
                profile,
                Nclx {
                    primaries: 9,
                    transfer: 16 | 18,
                    matrix: 9,
                    full_range: false
                }
            ))
    {
        return Err(Invalid("color profile"));
    }
    let required = PlanarInfo::required_bytes(image.width, image.height, format).ok_or(Limit)?;
    if image.bytes.len() != required
        || format.bit_depth() == 10 && !heif_pixels::valid_ten(&image.bytes)
        || format.bit_depth() == 12 && !heif_pixels::valid_twelve(&image.bytes)
    {
        return Err(Invalid("planar samples"));
    }
    let Some((samples, depth, premultiplied)) = alpha else {
        return Ok(None);
    };
    mask(samples, (image.width, image.height), depth, premultiplied).map(Some)
}

pub(crate) fn mask(
    samples: &[u8],
    (w, h): (u32, u32),
    depth: u8,
    premultiplied: bool,
) -> Result<Mask<'_>, EncodeError> {
    let format = alpha_format(samples, (w * h) as usize, depth)?;
    Ok(Mask {
        samples,
        format,
        premultiplied,
    })
}

// Both entry points have checked the buffer, geometry and colour profile.
// Even tile dimensions keep every origin aligned to the chroma lattice.
pub(crate) fn encode_tile(
    image: &PlanarImage,
    mask: Option<Mask<'_>>,
    origin: (u32, u32),
    buf: &mut Vec<u8>,
    options: GridEncodeOptions,
) -> Result<EncodedTile, EncodeError> {
    let (w, h) = options.tile_size;
    let size = (image.width, image.height);
    let data = tile_bytes(
        &image.bytes,
        size,
        image.format,
        origin,
        options.tile_size,
        buf,
    )?;
    let input = if image.source_color.full_range {
        Input::Planar(data, image.format)
    } else {
        Input::HdrPlanar(data, image.source_color.transfer)
    };
    let color = encode_input(input, w, h, options.color, options.threads, None)?;
    let Some(mask) = mask else {
        return Ok((color, None));
    };
    // The colour codec has released its borrow. Reuse its scratch space.
    let alpha = encode_mask(mask, size, origin, buf, options)?;
    Ok((color, Some(alpha)))
}

pub(crate) fn encode_mask(
    mask: Mask<'_>,
    size: (u32, u32),
    origin: (u32, u32),
    buf: &mut Vec<u8>,
    options: GridEncodeOptions,
) -> Result<Vec<u8>, EncodeError> {
    let (w, h) = options.tile_size;
    let opts = AlphaOptions {
        color: options.color,
        alpha: options.alpha,
        threads: Some(options.threads),
        premultiplied: mask.premultiplied,
    };
    let samples = tile_bytes(
        mask.samples,
        size,
        mask.format,
        origin,
        options.tile_size,
        buf,
    )?;
    encode_alpha(samples, w, h, mask.format, opts, None)
}

fn tile_bytes<'a>(
    mut src: &'a [u8],
    size: (u32, u32),
    format: Format,
    (x, y): (u32, u32),
    (w, h): (u32, u32),
    buf: &'a mut Vec<u8>,
) -> Result<&'a [u8], EncodeError> {
    if size == (w, h) {
        return Ok(src);
    }
    let unit = format.bytes_per_sample();
    let len = PlanarInfo::required_bytes(w, h, format).ok_or(Limit)?;
    buf.clear();
    buf.try_reserve_exact(len).map_err(|_| Limit)?;
    for plane in 0..format.plane_count() {
        let (dx, dy) = if plane == 0 {
            (1, 1)
        } else {
            (
                format.chroma_divisor() as u32,
                format.chroma_divisor_y() as u32,
            )
        };
        let width = size.0.div_ceil(dx);
        let height = size.1.div_ceil(dy);
        let (samples, rest) = src.split_at(width as usize * height as usize * unit);
        append_rect(
            buf,
            samples,
            (width, height),
            (x / dx, y / dy),
            (w / dx, h / dy),
            unit,
        );
        src = rest;
    }
    debug_assert_eq!(buf.len(), len);
    Ok(buf)
}
