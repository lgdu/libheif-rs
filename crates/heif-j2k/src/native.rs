// SPDX-License-Identifier: LGPL-3.0-or-later
//! Checked JPEG 2000 layout and native-depth still images.
use super::*;
use heif_core::uncompressed::{Image, Layout as Planes, SampleFormat, Sampling, kind};

/// Additional ceilings for reading the main header. A zero setting means no
/// extra limit. The implementation's own caps always apply. The byte budget
/// estimates OpenJPEG's per-tile metadata, not total decoder working memory.
#[derive(Debug, Default, Clone, Copy, Eq, PartialEq)]
pub struct DecodeLimits {
    pub max_tiles: u64,
    pub max_tile_header_bytes: u64,
}

impl DecodeLimits {
    pub(super) fn check(self, packet: &[u8], backend: DecoderBackend) -> Result<()> {
        if packet.len() > 256 << 20 {
            return Err(ItemError::Limit.into());
        }
        let h = jpeg2000::MainHeader::parse(packet)?;
        h.check_tile_budget(packet.len(), self.max_tiles, self.max_tile_header_bytes)?;
        if !packet.ends_with(&[0xff, 0xd9]) {
            // The layout passed admission but the coded image is incomplete.
            // Report decode failure without sending incomplete data to C.
            return Err(Error::Decode(decoder_info(backend)?.backend));
        }
        Ok(())
    }
}

/// Apply explicit tile budgets and decode through the selected backend.
/// Use [decode_native_with_backend] for unsigned 16-bit planes.
pub fn decode_planar_with_limits(
    file: &[u8],
    backend: DecoderBackend,
    limits: DecodeLimits,
) -> Result<PlanarImage> {
    let (item, info, palette) = primary(file, backend, limits)?;
    planar(info, &item.data, item.color, palette.as_ref(), backend)
}

fn shape(chroma: u8, depth: u8) -> Planes {
    match chroma {
        0 => Planes::mono(depth.into()),
        1 => Planes::yuv(depth.into(), Sampling::Yuv420),
        2 => Planes::yuv(depth.into(), Sampling::Yuv422),
        _ => Planes::yuv(depth.into(), Sampling::Full),
    }
}

fn layout(w: u32, h: u32, chroma: u8, depth: u8) -> Result<Layout> {
    let format = match chroma {
        0 => Format::I400,
        1 => Format::I420,
        2 => Format::I422,
        _ => Format::I444,
    };
    let mut layout = Layout::new(w, h, format)?;
    layout.depth = depth.into();
    Ok(layout)
}

/// Policy for palette indices outside the table. Applies after sign extension.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum IndexPolicy {
    /// Reject negative indices and indices at or above the number of rows.
    #[default]
    Strict,
    /// Repeat the nearest endpoint, as in OpenJPEG's JP2 palette expansion.
    Clamp,
}

pub(super) fn expand_palette(
    info: Codestream,
    packet: &[u8],
    palette: &jpeg2000::RgbPalette,
    backend: DecoderBackend,
    mut rgb: [&mut [u8]; 3],
    mut alpha: Option<&mut [u8]>,
    policy: IndexPolicy,
) -> Result<()> {
    let mut l = layout(info.width, info.height, 0, info.depth)?;
    l.signed_index = u32::from(palette.signed_index());
    let index_format = jpeg2000::PaletteColumn {
        depth: info.depth,
        signed: palette.signed_index(),
    };
    let index_bytes = if info.depth > 8 { 2 } else { 1 };
    let widths = palette
        .rgb_columns()
        .map(|c| usize::from(c.depth).div_ceil(8));
    let opacity_bytes = usize::from(palette.alpha_depth().unwrap_or(0)).div_ceil(8);
    let count = (info.width as usize)
        .checked_mul(info.height as usize)
        .ok_or(ItemError::Limit)?;
    let len = count.checked_mul(index_bytes).ok_or(ItemError::Limit)?;
    let indices = decode_bytes(info, packet, l, len, backend)?;
    for (i, index) in indices.chunks_exact(index_bytes).enumerate() {
        let value = if index_bytes == 2 {
            u16::from_le_bytes([index[0], index[1]])
        } else {
            u16::from(index[0])
        };
        let value = index_format.value(value)?;
        let row = match policy {
            IndexPolicy::Strict => {
                u16::try_from(value).map_err(|_| ItemError::Invalid("pclr index"))?
            }
            IndexPolicy::Clamp => value.clamp(0, palette.rows() as i32 - 1) as u16,
        };
        let rgba = palette.rgba(row)?;
        if let Some(plane) = alpha.as_deref_mut() {
            let at = i * opacity_bytes;
            plane[at..at + opacity_bytes].copy_from_slice(&rgba[3].to_le_bytes()[..opacity_bytes]);
        }
        for ((plane, v), sample_bytes) in rgb.iter_mut().zip(rgba).zip(widths) {
            let start = i * sample_bytes;
            plane[start..start + sample_bytes].copy_from_slice(&v.to_le_bytes()[..sample_bytes]);
        }
    }
    Ok(())
}

/// Reconstructed indexed channels in RGB(A) order at their original precisions.
/// The samples are not multiplied or divided by opacity during decoding.
#[derive(Debug)]
pub struct IndexedImage {
    pub image: Image,
    pub premultiplied: bool,
}

fn indexed(
    item: &PrimaryItem<'_>,
    info: Codestream,
    palette: &jpeg2000::RgbPalette,
    backend: DecoderBackend,
    policy: IndexPolicy,
) -> Result<IndexedImage> {
    let mut layout = Planes::rgb(palette.depth().into(), palette.alpha_depth().is_some());
    let formats = palette
        .rgb_columns()
        .into_iter()
        .chain(palette.alpha_column());
    for (component, format) in layout.components.iter_mut().zip(formats) {
        component.depth = format.depth.into();
        if format.signed {
            component.format = SampleFormat::Signed;
        }
    }
    let mut image = layout.blank(info.width, info.height)?;
    image.color = item.color;
    let [r, g, b, tail @ ..] = image.planes.as_mut_slice() else {
        unreachable!()
    };
    expand_palette(
        info,
        &item.data,
        palette,
        backend,
        [r, g, b],
        tail.first_mut().map(Vec::as_mut_slice),
        policy,
    )?;
    Ok(IndexedImage {
        image,
        premultiplied: palette.is_premultiplied(),
    })
}

/// Decode a JPEG 2000 palette, including straight and premultiplied opacity.
/// Each component retains its signedness and precision, from 1 to 16 bits.
/// Indices outside the table fail. See [decode_indexed_with_policy].
pub fn decode_indexed_with_backend(
    file: &[u8],
    backend: DecoderBackend,
    limits: DecodeLimits,
) -> Result<IndexedImage> {
    decode_indexed_with_policy(file, backend, limits, IndexPolicy::Strict)
}

/// Decode indexed samples with an explicit out-of-table policy. Signed
/// indices require the OpenJPEG backend. The output retains the low
/// declared bits of each component in dense little-endian sample slots.
pub fn decode_indexed_with_policy(
    file: &[u8],
    backend: DecoderBackend,
    limits: DecodeLimits,
    policy: IndexPolicy,
) -> Result<IndexedImage> {
    let (item, info, palette) = primary(file, backend, limits)?;
    let palette = palette.ok_or(ItemError::Missing("pclr"))?;
    indexed(&item, info, &palette, backend, policy)
}

/// Decode unsigned 8/10/12/16-bit monochrome, indexed RGB, straight RGBA
/// or YCbCr to separate dense little-endian component buffers. Use
/// [decode_indexed_with_backend] when opacity may be premultiplied.
/// Nonzero chroma phases require [crate::decode_resolution].
pub fn decode_native_with_backend(
    file: &[u8],
    backend: DecoderBackend,
    limits: DecodeLimits,
) -> Result<Image> {
    let (item, info, palette) = primary(file, backend, limits)?;
    let (w, h) = (info.width, info.height);
    let l = layout(w, h, info.chroma, info.depth)?;
    if let Some(palette) = palette {
        if palette.is_premultiplied() {
            return Err(ItemError::Unsupported(
                "use decode_indexed_with_backend for premultiplied opacity",
            )
            .into());
        }
        return Ok(indexed(&item, info, &palette, backend, IndexPolicy::Strict)?.image);
    }
    let shape = shape(info.chroma, info.depth);
    let mut output = shape.blank(w, h)?;
    output.color = item.color;
    let len = output.planes.iter().map(Vec::len).sum();
    let bytes = decode_bytes(info, &item.data, l, len, backend)?;
    let mut src = bytes.as_slice();
    for plane in &mut output.planes {
        let (data, rest) = src.split_at(plane.len());
        plane.copy_from_slice(data);
        src = rest;
    }
    Ok(output)
}

/// Encode unsigned monochrome, Y/Cb/Cr in that order, or planar RGB8.
/// As in the upstream encoders, RGB8 is converted to full-range BT.601
/// YCbCr 4:4:4 before coding. Lossless mode preserves the converted values.
/// Unsigned 16-bit input uses OpenJPEG.
pub fn encode_native(image: &Image, encoder: Encoder<'_>) -> Result<Vec<u8>> {
    let (w, h) = (image.width, image.height);
    let components = &image.layout.components;
    let bad = ItemError::Unsupported("JPEG 2000 native component layout");
    if components
        .iter()
        .any(|c| c.format != SampleFormat::Unsigned)
    {
        return Err(bad.into());
    }
    if components
        .iter()
        .map(|c| c.kind)
        .eq([kind::RED, kind::GREEN, kind::BLUE])
    {
        if components.iter().any(|c| c.depth != 8) || image.layout.sampling != Sampling::Full {
            return Err(bad.into());
        }
        let rgb = image.to_rgb8_interleaved()?;
        let bytes = heif_pixels::packed_to_i444(&rgb, w, h, false).map_err(Error::Pixels)?;
        let planar = PlanarImage {
            width: w,
            height: h,
            format: Format::I444,
            bytes,
            source_color: ENCODE_COLOR,
        };
        return encode_planar(&planar, encoder);
    }
    if components.first().is_some_and(|c| c.depth != 16) {
        let planar = PlanarImage::try_from(image).map_err(Error::Pixels)?;
        return encode_planar(&planar, encoder);
    }
    if !matches!(encoder, Encoder::OpenJpeg(_)) {
        return Err(bad.into());
    }
    let chroma = match (image.layout.is_monochrome(), image.layout.sampling) {
        (true, Sampling::Full) => 0,
        (false, Sampling::Yuv420) => 1,
        (false, Sampling::Yuv422) => 2,
        (false, Sampling::Full) => 3,
        _ => return Err(bad.into()),
    };
    let color = image.color.unwrap_or(ENCODE_COLOR);
    let shape = shape(chroma, 16);
    if !components
        .iter()
        .map(|c| (c.kind, c.depth))
        .eq(shape.components.iter().map(|c| (c.kind, c.depth)))
        || image.planes.len() != components.len()
        || chroma != 0 && color.matrix == 0
    {
        return Err(bad.into());
    }
    let layout = layout(w, h, chroma, 16)?;
    let len = shape.packet_size(w, h)?;
    let mut bytes = heif_pixels::reserve_pixels(len).map_err(Error::Pixels)?;
    for (i, plane) in image.planes.iter().enumerate() {
        let (pw, ph) = shape.dimensions(i, w, h)?;
        if plane.len() != pw as usize * ph as usize * 2 {
            return Err(ItemError::Invalid("JPEG 2000 plane size").into());
        }
        bytes.extend_from_slice(plane);
    }
    let packet = encode_bytes(&bytes, layout, chroma, encoder)?;
    Ok(SingleImage::Jpeg2000 {
        header: &jpeg2000::header(chroma == 0),
        packet: &packet,
    }
    .mux_jpeg2000(color)?)
}
