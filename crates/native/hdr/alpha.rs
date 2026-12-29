// SPDX-License-Identifier: LGPL-3.0-or-later
//! Resolve associated colour before applying the transfer and gain.
use super::{Base, Compose, Invalid, IsoHdrOptions, Result, index, render_iso};
use crate::{AlphaMode, PixelError, WideFormat, alpha_grid};
use heif_core::{Grid, ImageIndex};
use heif_pixels::{Output, unpremultiply_sample};

/// The image selected by the file's ISO presentation metadata. The variants
/// distinguish encoded base samples from a rendered linear-light image.
#[derive(Debug)]
pub enum IsoRgbaRendition {
    /// Primary image in its original transfer function and association.
    /// Channels use little-endian words at the wide decoder's output depth.
    Base {
        image: heif_pixels::WideImage,
        premultiplied: bool,
    },
    /// Straight linear RGBA16. A reverse gain map can select SDR here.
    Alternate(HdrRgbaImage),
}

/// Decode the file's preferred ISO rendition. A missing preference, a
/// hidden tone map or a missing tmap brand selects the primary image.
/// No gain image is decoded unless the alternate is selected.
pub fn decode_preferred_iso_rgba(data: &[u8]) -> Result<IsoRgbaRendition> {
    decode_preferred_iso_rgba_with_options(data, IsoHdrOptions::default())
}

/// Like [`decode_preferred_iso_rgba`], with a shared thread budget. Only
/// the alternate uses the display headroom and target primaries. Base
/// samples follow [`crate::decode_wide_rgba`], including the default alpha
/// precision policy. Invalid preferences and errors decoding a selected
/// alternate are returned to the caller. Use [`crate::decode_wide_rgba`]
/// explicitly to request the primary image unconditionally.
pub fn decode_preferred_iso_rgba_with_options(
    data: &[u8],
    options: IsoHdrOptions,
) -> Result<IsoRgbaRendition> {
    let index = index(data, options.threads)?;
    match index.preferred_iso_rendition().map_err(super::Container)? {
        heif_core::IsoRendition::Base => {
            let (image, premultiplied) = crate::rgba::wide_rgba_indexed(
                index,
                None,
                WideFormat::RgbaLe,
                options.threads,
                heif_pixels::AlphaPrecision::Preserve,
            )?;
            Ok(IsoRgbaRendition::Base {
                image,
                premultiplied,
            })
        }
        heif_core::IsoRendition::Alternate => {
            render_indexed(index, options).map(IsoRgbaRendition::Alternate)
        }
    }
}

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

impl HdrRgbaImage {
    /// Consume the straight linear image and return little-endian RGBA16
    /// premultiplied in place. Keep the original dimensions and headroom
    /// alongside these bytes. Alpha itself is independent of HDR headroom.
    pub fn into_premultiplied_rgba16_le(mut self) -> std::result::Result<Vec<u8>, PixelError> {
        if WideFormat::RgbaLe.required_bytes(self.width, self.height) != Some(self.rgba16_le.len())
        {
            return Err(PixelError::Layout);
        }
        AlphaMode::Straight.convert_rgba16_le(&mut self.rgba16_le, AlphaMode::Premultiplied)?;
        Ok(self.rgba16_le)
    }
}

/// Apply the Apple Y8 gain map to an 8-bit sRGB HEVC grid, preserving
/// straight coverage at its original depth until the final RGBA16 write.
/// Premultiplied colours are unassociated before linearisation.
#[cfg(not(heif_av1))]
pub fn decode_hdr_rgba(data: &[u8]) -> Result<HdrRgbaImage> {
    decode_hdr_rgba_with_threads(data, 1)
}

/// Like [`decode_hdr_rgba`], using 1–64 workers per grid.
#[cfg(not(heif_av1))]
pub fn decode_hdr_rgba_with_threads(data: &[u8], threads: u32) -> Result<HdrRgbaImage> {
    let index = index(data, threads)?;
    if let Some(nested) = alpha_grid::Nested::decode(&index, None, threads, None)? {
        return render_nested(nested, threads, |base| super::render_apple(&index, base));
    }
    render(&index, crate::iso_base(&index)?, threads, |base| {
        super::render_apple(&index, base)
    })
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
/// An 8-, 10- or 12-bit alpha plane retains its own precision irrespective
/// of the base depth. For a `prem` base, divide encoded RGB by coverage,
/// rounding to the nearest base code before linearisation and gain. With
/// zero coverage, associated pixels return black even with a gain offset.
/// Straight input preserves colour at zero coverage. No background is mixed.
pub fn decode_iso_hdr_rgba_with_options(
    data: &[u8],
    options: IsoHdrOptions,
) -> Result<HdrRgbaImage> {
    render_indexed(index(data, options.threads)?, options)
}

fn render_indexed(index: ImageIndex<'_>, options: IsoHdrOptions) -> Result<HdrRgbaImage> {
    if let Some((nested, item)) = super::nested_iso(&index, options.threads, true)? {
        return render_nested(nested, options.threads, |base| {
            render_iso(&index, base, item, options)
        });
    }
    let grid = crate::iso_base(&index)?;
    render(&index, grid, options.threads, |base| {
        render_iso(&index, base, super::Rendition::resolve(&index)?, options)
    })
}

fn render_nested(
    nested: alpha_grid::Nested<'_>,
    threads: u32,
    compose: impl FnOnce(Base<'_>) -> Result<super::HdrImage>,
) -> Result<HdrRgbaImage> {
    let icc = nested.icc_profile;
    let (image, alpha, prem) = nested.coverage();
    let mut base = Base::planar(image, icc, threads);
    if prem {
        base.premultiplied = Some(alpha.as_ref().ok_or(Invalid("missing prem alpha"))?);
    }
    let rgb = compose(base)?;
    pack(rgb, alpha, prem)
}

fn render(
    index: &ImageIndex<'_>,
    mut grid: Grid<'_>,
    threads: u32,
    compose: impl FnOnce(Base<'_>) -> Result<super::HdrImage>,
) -> Result<HdrRgbaImage> {
    let alpha = alpha_grid::coverage(index, &mut grid, threads, None)?;
    let premultiplied = alpha_grid::premultiplied(index);
    let mut base = Base::new(grid, threads);
    if premultiplied {
        base.premultiplied = Some(alpha.as_ref().ok_or(Invalid("missing prem alpha"))?);
    }
    let rgb = compose(base)?;
    pack(rgb, alpha, premultiplied)
}

fn pack(rgb: super::HdrImage, alpha: Option<Output>, premultiplied: bool) -> Result<HdrRgbaImage> {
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
        let a = alpha.as_ref().map_or(u16::MAX, |plane| {
            expand(sample(plane, i), plane.format.bit_depth())
        });
        if premultiplied && a == 0 {
            rgba16_le[8 * i..8 * i + 6].fill(0);
        } else {
            rgba16_le.copy_within(6 * i..6 * i + 6, 8 * i);
        }
        rgba16_le[8 * i + 6..8 * i + 8].copy_from_slice(&a.to_le_bytes());
    }
    Ok(HdrRgbaImage {
        width: rgb.width,
        height: rgb.height,
        headroom: rgb.headroom,
        rgba16_le,
    })
}

#[inline]
pub(super) fn sample(plane: &Output, i: usize) -> u16 {
    if plane.format.bit_depth() == 8 {
        u16::from(plane.bytes[i])
    } else {
        u16::from_le_bytes([plane.bytes[2 * i], plane.bytes[2 * i + 1]])
    }
}

// Expand coverage directly, without a precision-losing trip through
// the colour depth. Unlike colour, it is independent of display headroom.
#[inline]
pub(super) fn expand(code: u16, depth: u8) -> u16 {
    if depth == 8 {
        return code * 257;
    }
    let max = (1u32 << depth) - 1;
    ((u32::from(code) * 65535 + max / 2) / max) as u16
}

/// Adapt just the incoming strips. The ordinary compositor still handles
/// the EOTF, gain sampling, primary conversion and output quantisation.
pub(super) struct Unassociate<'a> {
    pub(super) alpha: &'a Output,
    pub(super) compositor: &'a dyn Compose,
}

impl Compose for Unassociate<'_> {
    fn base_depth(&self) -> u8 {
        self.compositor.base_depth()
    }

    fn progressive(&self) -> bool {
        self.compositor.progressive()
    }

    fn size(&self) -> (usize, usize) {
        self.compositor.size()
    }

    fn row(&self, x: usize, y: usize, src: &[u8], dst: &mut [u8], flip: bool) {
        // Alpha was already oriented onto the display canvas. Reverse
        // only the colour source when a tile still needs horizontal flip.
        const BLOCK: usize = 256;
        let mut buffer = [0; BLOCK * 6];
        let alpha_max = (1u16 << self.alpha.format.bit_depth()) - 1;
        let start = y * self.alpha.width as usize + x;
        let step = if self.base_depth() == 8 { 3 } else { 6 };
        for (block, out) in dst.chunks_mut(BLOCK * 6).enumerate() {
            let offset = block * BLOCK;
            let rgb = &mut buffer[..out.len() / 6 * step];
            for (i, pixel) in rgb.chunks_exact_mut(step).enumerate() {
                let a = sample(self.alpha, start + offset + i);
                let pos = if flip {
                    src.len() - (offset + i + 1) * step
                } else {
                    (offset + i) * step
                };
                let raw = &src[pos..pos + step];
                if step == 3 {
                    for (v, &c) in pixel.iter_mut().zip(raw) {
                        *v = unpremultiply_sample(c.into(), a, 255, alpha_max) as u8;
                    }
                } else {
                    for (pair, b) in pixel.chunks_exact_mut(2).zip(raw.chunks_exact(2)) {
                        let c = u16::from_le_bytes([b[0], b[1]]);
                        let value = unpremultiply_sample(c, a, 1023, alpha_max);
                        pair.copy_from_slice(&value.to_le_bytes());
                    }
                }
            }
            self.compositor.row(x + offset, y, rgb, out, false);
        }
    }
}
