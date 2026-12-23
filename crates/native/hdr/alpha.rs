// SPDX-License-Identifier: LGPL-3.0-or-later
//! Render colour independently of straight alpha, retaining full coverage.
use super::{IsoHdrOptions, Result, Unsupported, index, render_iso};
use crate::alpha_grid;

/// Linear RGB16 plus straight alpha, packed as little-endian RGBA words.
/// RGB uses the [`super::HdrImage`] headroom convention. Coverage uses
/// 0 for fully transparent and 65535 for fully opaque, independent of HDR.
#[derive(Debug)]
pub struct HdrRgbaImage {
    pub width: u32,
    pub height: u32,
    pub headroom: f32,
    pub rgba16_le: Vec<u8>,
}

/// Render a version-zero ISO gain map at the alternate headroom with alpha.
pub fn decode_iso_hdr_rgba(data: &[u8]) -> Result<HdrRgbaImage> {
    decode_iso_hdr_rgba_with_options(data, IsoHdrOptions::default())
}

/// Like [`decode_iso_hdr_rgba`] with a worker budget from 1 through 64.
pub fn decode_iso_hdr_rgba_with_threads(data: &[u8], threads: u32) -> Result<HdrRgbaImage> {
    decode_iso_hdr_rgba_with_options(
        data,
        IsoHdrOptions {
            threads,
            ..Default::default()
        },
    )
}

/// Apply the gain only to RGB. An absent alpha image produces full coverage.
/// Premultiplied input is rejected because the transfer and the gain must
/// operate on straight samples. No background is composited.
pub fn decode_iso_hdr_rgba_with_options(
    data: &[u8],
    options: IsoHdrOptions,
) -> Result<HdrRgbaImage> {
    let index = index(data, options.threads)?;
    let mut grid = crate::iso_base(&index)?;
    if alpha_grid::premultiplied(&index) {
        return Err(Unsupported("premultiplied ISO HDR base"));
    }
    let alpha = alpha_grid::coverage(&index, &mut grid, options.threads, None)?;
    let rgb = render_iso(&index, grid, options)?;
    #[cfg(all(heif_av1, feature = "bench"))]
    let _write = crate::stages::compose();
    // Expand backwards so the RGB16 and RGBA16 frames share storage.
    let mut rgba16_le = rgb.rgb16_le;
    let count = rgba16_le.len() / 6;
    rgba16_le
        .try_reserve_exact(2 * count)
        .map_err(|_| crate::DecodeError::Limit)?;
    rgba16_le.resize(8 * count, 0);
    for i in (0..count).rev() {
        rgba16_le.copy_within(6 * i..6 * i + 6, 8 * i);
        let a = match &alpha {
            None => u16::MAX,
            Some(a) if a.format.bit_depth() == 8 => u16::from(a.bytes[i]) * 257,
            Some(a) => {
                let max = (1u32 << a.format.bit_depth()) - 1;
                let value = u16::from_le_bytes([a.bytes[2 * i], a.bytes[2 * i + 1]]);
                ((u32::from(value) * 65535 + max / 2) / max) as u16
            }
        };
        rgba16_le[8 * i + 6..8 * i + 8].copy_from_slice(&a.to_le_bytes());
    }
    Ok(HdrRgbaImage {
        width: rgb.width,
        height: rgb.height,
        headroom: rgb.headroom,
        rgba16_le,
    })
}
