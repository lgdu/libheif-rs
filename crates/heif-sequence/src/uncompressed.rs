// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{DecodeError, PlanarImage, Result};
use heif_core::{
    Nclx,
    uncompressed::{Image, SampleFormat, Sampling, kind},
};
use heif_pixels::Format;

/// Preserve the generic player's planar contract. The typed UncompressedTrack
/// API exposes arbitrary native components without silently dropping channels.
pub(super) fn planar(image: Image) -> Result<PlanarImage> {
    let layout = &image.layout;
    let bad = DecodeError::Invalid("use UncompressedTrack for custom components");
    let depth = layout.components[0].depth;
    let d = match depth {
        8 => 0,
        10 => 1,
        12 => 2,
        _ => return Err(bad),
    };
    if layout
        .components
        .iter()
        .any(|c| c.depth != depth || c.format != SampleFormat::Unsigned)
    {
        return Err(bad);
    }
    let mono = layout.is_monochrome();
    let rgb = layout.components.iter().any(|c| c.kind == kind::RED);
    let order: &[u16] = if mono {
        &[kind::MONO]
    } else if rgb {
        &[kind::GREEN, kind::BLUE, kind::RED]
    } else {
        &[kind::Y, kind::CB, kind::CR]
    };
    if order.len() != layout.components.len() {
        return Err(bad);
    }
    let format = if mono {
        [Format::I400, Format::I400p10, Format::I400p12]
    } else {
        match layout.sampling {
            Sampling::Full => [Format::I444, Format::I444p10, Format::I444p12],
            Sampling::Yuv420 => [Format::I420, Format::I420p10, Format::I420p12],
            Sampling::Yuv422 => [Format::I422, Format::I422p10, Format::I422p12],
            Sampling::Yuv411 => return Err(bad),
        }
    }[d];
    let mut color = image.color.unwrap_or(heif_pixels::ENCODE_COLOR);
    if rgb {
        color = Nclx { matrix: 0, ..color }
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(image.planes.iter().map(Vec::len).sum())
        .map_err(|_| DecodeError::Container(heif_core::ItemError::Limit))?;
    for k in order {
        let i = layout
            .components
            .iter()
            .position(|c| c.kind == *k)
            .ok_or(DecodeError::Invalid("uncv channel order"))?;
        bytes.extend_from_slice(&image.planes[i]);
    }
    Ok(PlanarImage {
        width: image.width,
        height: image.height,
        format,
        bytes,
        source_color: color,
    })
}
