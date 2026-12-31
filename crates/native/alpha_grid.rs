// SPDX-License-Identifier: LGPL-3.0-or-later
//! Join a colour canvas with its independently tiled coverage plane.
use crate::{
    DecodeError::{self, Container, Invalid, Unsupported},
    RgbaImage, WideFormat, WideImage,
    grid::{self, Target},
    grid_format,
    native::Timing,
};
use heif_core::{Grid, ImageIndex};
use heif_pixels::{AlphaPrecision, Output};

type Result<T> = std::result::Result<T, DecodeError>;

/// Decode the stored coverage independently. Only clear the opaque renderer
/// guard after validating the alpha plane and its displayed dimensions.
pub(super) fn coverage(
    index: &ImageIndex<'_>,
    color: &mut Grid<'_>,
    threads: u32,
    timing: Option<&mut Timing>,
) -> Result<Option<Output>> {
    coverage_impl::<false>(index, color, threads, timing, false)
}

/// libavif takes the alpha range from the coded plane. Colour properties
/// associated with the alpha auxiliary cannot override this signal.
#[cfg(heif_av1)]
pub(super) fn coded_coverage(
    index: &ImageIndex<'_>,
    color: &mut Grid<'_>,
    threads: u32,
    stored_tiles: bool,
) -> Result<Option<Output>> {
    coverage_impl::<true>(index, color, threads, None, stored_tiles)
}

fn coverage_impl<const CODED_RANGE: bool>(
    index: &ImageIndex<'_>,
    color: &mut Grid<'_>,
    threads: u32,
    timing: Option<&mut Timing>,
    stored_tiles: bool,
) -> Result<Option<Output>> {
    if !color.has_alpha {
        return Ok(None);
    }
    let (mut alpha, shared) = resolve(index, color, true)?;
    if stored_tiles {
        alpha.ignore_tile_transformations().map_err(Container)?;
    }
    if !shared && grid_format(&alpha)?.plane_count() != 1 {
        return Err(Unsupported("alpha dimensions or sampling"));
    }
    if CODED_RANGE {
        alpha.color = None;
        for tile in &mut alpha.tiles {
            tile.color = None;
        }
    }
    let out = grid::render(alpha, threads, timing, Target::Alpha)?;
    let out = fit(out, color.display_dimensions().map_err(Container)?)?;
    color.has_alpha = false;
    Ok(Some(out))
}

pub(super) fn fit(mut out: Output, (w, h): (u32, u32)) -> Result<Output> {
    if (out.width, out.height) != (w, h) {
        // Resample a single plane after the mask's own transforms. Do this
        // at native precision before either association or gain is applied.
        let mask = out.into_planar().scale(w, h)?;
        out = Output {
            width: w,
            height: h,
            format: mask.format,
            bytes: mask.bytes,
            color: mask.source_color,
        };
    }
    Ok(out)
}

/// Resolve geometry without decoding any coded samples. AVIF permits
/// coverage to come from the Y plane of a matching set of colour tiles.
pub(super) fn resolve<'a>(
    index: &ImageIndex<'a>,
    color: &Grid<'a>,
    transform: bool,
) -> Result<(Grid<'a>, bool)> {
    #[cfg(heif_av1)]
    let mask = index.avif_alpha_grid();
    #[cfg(not(heif_av1))]
    let mask = index.heic_alpha_grid();
    let mut alpha = mask
        .map_err(Container)?
        .ok_or(Invalid("missing alpha grid"))?;
    let clipped = transform && alpha.aperture_is_clipped().map_err(Container)?;
    if transform {
        #[cfg(not(heif_av1))]
        crate::apply_coded_aperture(&mut alpha)?;
    } else {
        alpha.ignore_transformations().map_err(Container)?;
    }
    if alpha.id == color.id
        && (alpha.tiles[0].width, alpha.tiles[0].height)
            != (color.tiles[0].width, color.tiles[0].height)
    {
        return Err(Invalid("per-tile alpha dimensions"));
    }
    #[cfg(heif_av1)]
    let shared = crate::avif_alpha::shared_tiles(color, &mut alpha)?;
    #[cfg(not(heif_av1))]
    let shared = false;
    let mask_size = alpha.display_dimensions().map_err(Container)?;
    let base_size = color.display_dimensions().map_err(Container)?;
    // A synthetic per-tile grid or shared AV1 tiles cannot specify a
    // second resolution. Only independently coded coverage can be scaled.
    if mask_size != base_size {
        // An aligned coded mask on a grid with only one quarter-turn
        // missing has the original canvas, but transposed display axes.
        // Stretching that image (or an overhanging aperture) cannot
        // recover its registration. Preserve the aligned-grid error.
        let transposed = alpha.id == alpha.tiles[0].id
            && color.id != color.tiles[0].id
            && (alpha.width, alpha.height) == (color.width, color.height)
            && mask_size == (base_size.1, base_size.0);
        if shared || alpha.id == color.id || transposed || clipped {
            return Err(Unsupported("alpha dimensions or sampling"));
        }
    }
    Ok((alpha, shared))
}

fn tiled_primary(index: &ImageIndex<'_>, id: Option<u32>) -> Result<bool> {
    let primary = index.primary_id();
    let tiled = |i| index.item(i).is_some_and(|v| &v.kind == b"grid");
    Ok(id.is_none_or(|v| v == primary)
        && (tiled(primary)
            || (index.auxiliary_images(primary).any(tiled)
                && index
                    .alpha_image_id(primary)
                    .map_err(Container)?
                    .is_some_and(tiled))))
}

pub(super) fn premultiplied(index: &ImageIndex<'_>) -> bool {
    // All callers resolved the primary first. For per-tile masks, grid_plane
    // validates every reverse link. Rust requires uniform association.
    // The C visitor uses the first tile, like libheif with zero grid
    // workers, independent of which worker completes first.
    let primary = index.primary_id();
    let first = index
        .references()
        .find(|r| r.from == primary && &r.kind == b"dimg")
        .map(|r| r.to);
    index
        .references()
        .any(|r| &r.kind == b"prem" && (r.from == primary || Some(r.from) == first))
}

// Apply the same independent grid/coverage layout resolution as RGBA but
// retain the native sampling of the colour planes and original alpha depth.
pub(super) fn planar(
    index: &ImageIndex<'_>,
    id: Option<u32>,
    threads: u32,
    mut timing: Option<&mut Timing>,
) -> Result<Option<(crate::PlanarImage, Output, bool)>> {
    if let Some(nested) = Nested::decode(index, id, threads, timing.as_deref_mut())? {
        let (color, mask, prem) = nested.coverage();
        return Ok(Some((
            color,
            mask.ok_or(Unsupported("missing alpha image"))?,
            prem,
        )));
    }
    if !tiled_primary(index, id)? {
        return Ok(None);
    }
    let mut grid = crate::iso_base(index)?;
    let mask = coverage(index, &mut grid, threads, timing.as_deref_mut())?
        .ok_or(Unsupported("missing alpha image"))?;
    let image = grid::planar::assemble(&grid, threads, timing)?;
    Ok(Some((image, mask, premultiplied(index))))
}

pub(super) fn pack_planar(
    color: crate::PlanarImage,
    mask: Output,
    premultiplied: bool,
) -> Result<crate::AlphaImage> {
    if (color.width, color.height) != (mask.width, mask.height) {
        return Err(Unsupported("alpha dimensions"));
    }
    Ok(crate::AlphaImage {
        color,
        alpha: mask.bytes,
        alpha_bit_depth: mask.format.bit_depth(),
        premultiplied,
    })
}

pub(super) fn rgba8(
    index: &ImageIndex<'_>,
    id: Option<u32>,
    threads: u32,
    precision: AlphaPrecision,
    mut timing: Option<&mut Timing>,
) -> Result<Option<RgbaImage>> {
    if !tiled_primary(index, id)? {
        return Ok(None);
    }
    let mut grid = crate::iso_base(index)?;
    crate::rgba::check_rgba8_depth(grid_format(&grid)?.bit_depth(), grid.has_alpha)?;
    let mask = coverage(index, &mut grid, threads, timing.as_deref_mut())?;
    let rgb = grid::render(grid, threads, timing, Target::Rgb)?;
    pack_rgba8(rgb, mask, precision, premultiplied(index)).map(Some)
}

pub(super) fn pack_rgba8(
    rgb: Output,
    mask: Option<Output>,
    precision: AlphaPrecision,
    premultiplied: bool,
) -> Result<RgbaImage> {
    let mut rgba = heif_pixels::reserve_pixels(rgb.bytes.len() / 3 * 4)?;
    for (i, p) in rgb.bytes.chunks_exact(3).enumerate() {
        rgba.extend_from_slice(p);
        rgba.push(match &mask {
            None => 255,
            Some(a) if a.format.bit_depth() == 8 => a.bytes[i],
            Some(a) => {
                let value = u16::from_le_bytes([a.bytes[i * 2], a.bytes[i * 2 + 1]]);
                precision.alpha8(value, a.format)
            }
        });
    }
    Ok(RgbaImage {
        width: rgb.width,
        height: rgb.height,
        source_color: rgb.color,
        premultiplied,
        rgba,
    })
}

pub(super) fn wide(
    index: &ImageIndex<'_>,
    id: Option<u32>,
    threads: u32,
    format: WideFormat,
    precision: AlphaPrecision,
) -> Result<Option<(WideImage, bool)>> {
    if !tiled_primary(index, id)? {
        return Ok(None);
    }
    let mut grid = crate::iso_base(index)?;
    let mask = coverage(index, &mut grid, threads, None)?;
    let target = if mask.is_some() {
        Target::WideAlpha(format)
    } else {
        Target::Wide(format)
    };
    let out = grid::render(grid, threads, None, target)?;
    Ok(Some((
        pack_wide(out, mask, format, precision)?,
        premultiplied(index),
    )))
}

pub(super) fn pack_wide(
    mut out: Output,
    mask: Option<Output>,
    format: WideFormat,
    precision: AlphaPrecision,
) -> Result<WideImage> {
    let bit_depth = if let Some(mask) = mask {
        let step = mask.format.bytes_per_sample();
        let samples = mask.bytes.chunks_exact(step).map(|a| {
            if step == 1 {
                u16::from(a[0])
            } else {
                u16::from_le_bytes([a[0], a[1]])
            }
        });
        precision.pack_wide_alpha(out.format, mask.format, format, &mut out.bytes, samples)?
    } else {
        out.format.bit_depth().max(10)
    };
    Ok(WideImage {
        width: out.width,
        height: out.height,
        bit_depth,
        bytes: out.bytes,
        source_color: out.color,
        format,
    })
}

/// An independent mask is applied only after all nested inputs have been
/// combined and oriented. This avoids attaching root coverage to each tile.
pub(super) struct Nested<'a> {
    pub color: crate::PlanarImage,
    pub alpha: Option<crate::PlanarImage>,
    pub premultiplied: bool,
    pub icc_profile: Option<&'a [u8]>,
}

impl<'a> Nested<'a> {
    pub(super) fn decode(
        index: &ImageIndex<'a>,
        id: Option<u32>,
        threads: u32,
        mut timing: Option<&mut Timing>,
    ) -> Result<Option<Self>> {
        if id.is_some_and(|id| id != index.primary_id())
            || !(index.is_nested_derived(index.primary_id()) || index.has_derived_alpha())
        {
            return Ok(None);
        }
        let (graph, mask, premultiplied) = index.derived_primary_graphs().map_err(Container)?;
        let icc_profile = graph.root().icc_profile;
        let decoder = crate::DerivedDecoder::from_graph(graph, true)?;
        let alpha = if let Some(mask) = mask {
            let image = crate::DerivedDecoder::from_graph(mask, true)?
                .run(threads, timing.as_deref_mut())?;
            if image.format.plane_count() != 1 {
                return Err(Unsupported("non-monochrome alpha"));
            }
            Some(image)
        } else {
            None
        };
        let color = decoder.run(threads, timing)?;
        let alpha = match alpha {
            Some(a) if (a.width, a.height) != (color.width, color.height) => {
                Some(a.scale(color.width, color.height)?)
            }
            other => other,
        };
        Ok(Some(Self {
            color,
            alpha,
            premultiplied,
            icc_profile,
        }))
    }

    pub(super) fn views<T>(
        self,
        consume: impl FnOnce(crate::PlaneView<'_>, Option<crate::PlaneView<'_>>, bool) -> Result<T>,
    ) -> Result<T> {
        use crate::grid::chroma::Native;
        let color = Native::new(self.color);
        let mask = self.alpha.map(Native::new);
        consume(
            color.view(),
            mask.as_ref().map(Native::view),
            self.premultiplied,
        )
    }

    pub(super) fn coverage(self) -> (crate::PlanarImage, Option<Output>, bool) {
        let alpha = self.alpha.map(|a| Output {
            width: a.width,
            height: a.height,
            format: a.format,
            color: a.source_color,
            bytes: a.bytes,
        });
        (self.color, alpha, self.premultiplied)
    }
}
