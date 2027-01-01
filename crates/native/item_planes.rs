// SPDX-License-Identifier: LGPL-3.0-or-later
//! Visit an item and its optional coverage on the same coordinate system.
use super::{alpha_index, alpha_items, with_alpha_observed};
use crate::grid::progress::{Observed, Progress};
use crate::{
    DecodeError::{self, Container, Invalid, Unsupported},
    DerivedDecoder, OverlayDecoder, PlanarImage, PlaneView, alpha_grid,
    grid::{chroma::Native, planar},
    grid_format, with_tile,
};
use heif_core::{Grid, ImageIndex, PrimaryItem};
use heif_pixels::{GridProgress, ItemPlaneOptions};

type Result<T> = std::result::Result<T, DecodeError>;
type Observer<'a> = Option<&'a mut dyn FnMut(usize, usize) -> bool>;

/// Read native colour and optional coverage by item ID. Set
/// `ignore_transformations` to use stored coordinates for both, and
/// `autocorrect` to preserve explicitly signalled full range when the
/// container incorrectly declares limited range.
///
/// For a primary flat grid an observer receives (completed, total) on the
/// caller's thread, starting at zero. Returning true requests cancellation
/// after the next tile, matching the serial libheif protocol. Callbacks do
/// not outlive this call. Omit the observer to permit parallel assembly.
/// Nested derived graphs do not yet expose per-tile callbacks or signal
/// control. These requests fail explicitly instead of silently ignoring them.
pub fn with_item_planes<T>(
    data: &[u8],
    id: u32,
    threads: u32,
    options: ItemPlaneOptions,
    progress: Observer<'_>,
    consume: impl FnOnce(PlaneView<'_>, Option<PlaneView<'_>>, bool) -> T,
) -> Result<T> {
    visit(data, id, threads, options, progress, None, consume)
}

/// Parallel and nested callbacks for the synchronous C interface.
#[doc(hidden)]
pub fn with_item_planes_observed<T>(
    data: &[u8],
    id: u32,
    threads: u32,
    options: ItemPlaneOptions,
    observer: &dyn GridProgress,
    consume: impl FnOnce(PlaneView<'_>, Option<PlaneView<'_>>, bool) -> T,
) -> Result<T> {
    visit(data, id, threads, options, None, Some(observer), consume)
}

fn visit<T>(
    data: &[u8],
    id: u32,
    threads: u32,
    options: ItemPlaneOptions,
    progress: Observer<'_>,
    observer: Option<&dyn GridProgress>,
    consume: impl FnOnce(PlaneView<'_>, Option<PlaneView<'_>>, bool) -> T,
) -> Result<T> {
    let observed = observer
        .filter(|o| o.has_progress())
        .map(|events| Observed {
            events,
            workers: events.workers().min(64),
            options,
        });
    let mut index = match alpha_index(data, threads) {
        // The C directory can expose an unrelated hidden identity whose
        // target is absent. Only a separately addressable coded picture
        // may use this path. Keep the ordinary Rust visitor strict.
        Err(Container(heif_core::ItemError::Invalid("reference target"))) if observer.is_some() => {
            let index = ImageIndex::parse_for_libheif(data).map_err(Container)?;
            if !index
                .item(id)
                .is_some_and(|v| matches!(&v.kind, b"av01" | b"hvc1"))
                || !index.references().any(|r| {
                    &r.kind == b"dimg"
                        && index.item(r.to).is_none()
                        && index
                            .item(r.from)
                            .is_some_and(|v| &v.kind == b"iden" && v.hidden)
                })
            {
                return Err(Container(heif_core::ItemError::Invalid("reference target")));
            }
            index
        }
        // libheif brands the file after the primary image. For explicit
        // AV1 items inside HEIC (e.g. a thumbnail), validate the selected
        // codec and the primary independently. Keep primary brand checks.
        #[cfg(heif_av1)]
        Err(Unsupported("brand")) if observer.is_some() => {
            let ty = heif_core::FileType::parse(data).map_err(|_| Invalid("file type"))?;
            if !matches!(&ty.major_brand, b"heic" | b"heix")
                || !ty.compatible_brands().any(|b| &b == b"mif1")
            {
                return Err(Unsupported("brand"));
            }
            let index = ImageIndex::parse(data).map_err(Container)?;
            if index
                .item(index.primary_id())
                .is_none_or(|i| &i.kind != b"hvc1")
                || index.item(id).is_none_or(|i| &i.kind != b"av01")
            {
                return Err(Unsupported("brand"));
            }
            index
        }
        other => other?,
    };
    let kind = index.item(id).ok_or(Invalid("image item"))?.kind;
    let process = !options.ignore_transformations;
    let primary = id == index.primary_id();
    if primary && &kind == b"grid" && observer.is_some() {
        index.use_libheif_grid_alpha();
    }
    let nested = primary && (index.is_nested_derived(id) || index.has_derived_alpha());
    let flat_grid =
        !primary && observer.is_some() && &kind == b"grid" && !index.is_nested_derived(id);
    let graph = !flat_grid
        && (nested || &kind == b"iovl" || !primary && matches!(&kind, b"grid" | b"iden"));
    // Strict checks on nested coded leaves must not depend on whether
    // the C client registered a progress callback.
    let observed = observed.or_else(|| {
        observer
            .filter(|_| graph && options.strict)
            .map(|events| Observed {
                events,
                workers: events.workers().min(64),
                options,
            })
    });
    if graph
        && (options.autocorrect || (options.strict && observed.is_none()) || progress.is_some())
    {
        return Err(Unsupported("derived image decode options"));
    }
    let (color, mask, prem) = if &kind == b"iovl" {
        let canvas = if !primary && observer.is_some() {
            index.selected_overlay_image(id)
        } else {
            index.overlay_image(id)
        };
        let image = OverlayDecoder::from_image(canvas.map_err(Container)?, process)?
            .run_observed(threads, None, observed)?;
        (image, None, false)
    } else if nested || (!primary && observer.is_some() && !flat_grid && graph) {
        let (color, alpha, prem) = if primary {
            index.derived_primary_graphs()
        } else {
            index.selected_derived_graphs(id)
        }
        .map_err(Container)?;
        let decode = |graph| {
            DerivedDecoder::from_graph(graph, process)?.run_observed(threads, None, observed)
        };
        (decode(color)?, alpha.map(decode).transpose()?, prem)
    } else if flat_grid
        || primary
            && (&kind == b"grid"
                || index
                    .alpha_image_id(id)
                    .map_err(Container)?
                    .is_some_and(|a| index.item(a).is_some_and(|i| &i.kind == b"grid")))
    {
        grid_pair(
            &index,
            id,
            threads,
            options,
            progress,
            observed,
            observer.is_some(),
        )?
    } else if matches!(&kind, b"grid" | b"iden") {
        let graph = if observer.is_some() {
            index.selected_derived_image(id)
        } else {
            index.derived_image(id)
        };
        let image = DerivedDecoder::from_graph(graph.map_err(Container)?, process)?
            .run_observed(threads, None, observed)?;
        (image, None, false)
    } else {
        if process && !options.autocorrect && !options.strict {
            return with_alpha_observed(
                index,
                Some(id),
                threads,
                None,
                observer.filter(|o| o.wants_signal()),
                |view, mask, prem| {
                    if mask.as_ref().is_some_and(|a| a.format().plane_count() != 1) {
                        return Err(Unsupported("non-monochrome alpha"));
                    }
                    Ok(consume(view, mask, prem))
                },
            );
        }
        let (color, alpha, prem) = alpha_items(&index, Some(id))?;
        let transforms = |item: &PrimaryItem<'_>| {
            if process {
                index.coded_transforms(item.id).map_err(Container)
            } else {
                Ok((Vec::new(), 0))
            }
        };
        let (ops, crop) = transforms(&color)?;
        // Strict VUI checks need the original signal, not an owned copy of
        // every plane. Keep the decoder alive only through the callback.
        // Validate associations above even when they describe an identity.
        if alpha.is_none() && crate::transform::identity(&ops) && borrowable(&color, process) {
            let mut raw = color.coded_view();
            raw.color = None;
            if process {
                raw.clean_aperture = color.clean_aperture;
            }
            return with_tile(&raw, threads, None, |pic| {
                let view = pic.view();
                let profile = checked_profile(&color, view.source_color(), options, observer)?;
                Ok(consume(view.with_container_color(profile), None, prem))
            })?;
        }
        let color = decode_child(&color, threads, &ops, crop, options, observer)?;
        let mask = alpha
            .as_ref()
            .map(|item| {
                let (ops, crop) = transforms(item)?;
                decode_child(item, threads, &ops, crop, options, None)
            })
            .transpose()?;
        (color, mask, prem)
    };
    let mask = if let Some(a) = mask {
        if a.format.plane_count() != 1 && !(cfg!(heif_av1) && a.format.chroma_id() == 1) {
            return Err(Unsupported("non-monochrome alpha"));
        }
        Some(if (a.width, a.height) != (color.width, color.height) {
            a.into_luma()?.scale(color.width, color.height)?
        } else {
            a
        })
    } else {
        None
    };
    let color = Native::new(color);
    let mask = mask.map(Native::new);
    Ok(consume(
        color.view(),
        mask.as_ref().map(|a| a.view().luma()),
        prem,
    ))
}

/// Decode an independent coded packet selected by ImageIndex::tiled_item.
/// The caller applies the parent orientation after selection.
#[doc(hidden)]
pub fn decode_tiled_packet(
    item: &PrimaryItem<'_>,
    threads: u32,
    options: ItemPlaneOptions,
    observer: &dyn GridProgress,
) -> Result<PlanarImage> {
    if !(1..=64).contains(&threads)
        || item.has_transform
        || item.has_auxiliary
        || item.kind != if cfg!(heif_av1) { *b"av01" } else { *b"hvc1" }
    {
        return Err(Unsupported("tile packet"));
    }
    decode_child(item, threads, &[], 0, options, Some(observer))
}

/// Like the observed plane visitor, retain strict VUI checks and record the
/// original colour signal. Only a transformed, opaque primary can use this
/// path. All other requests stay with the ordinary item visitor.
#[cfg(not(heif_av1))]
#[doc(hidden)]
pub fn decode_transformed_rgb8_observed(
    data: &[u8],
    id: u32,
    threads: u32,
    options: ItemPlaneOptions,
    observer: &dyn GridProgress,
) -> Result<Option<heif_pixels::Image>> {
    use crate::grid::{Transform, still};
    if options.ignore_transformations || observer.has_progress() {
        return Ok(None);
    }
    let index = alpha_index(data, threads)?;
    if id != index.primary_id()
        || index.item(id).is_none_or(|i| &i.kind != b"hvc1")
        || index.has_derived_alpha()
    {
        return Ok(None);
    }
    let (color, alpha, prem) = alpha_items(&index, Some(id))?;
    if alpha.is_some() || prem {
        return Ok(None);
    }
    let (ops, _) = index.coded_transforms(id).map_err(Container)?;
    let mut raw = color.coded_view();
    raw.color = None;
    let layout = if let Some(layout) = still::quarter_turn(&color, &ops)? {
        layout
    } else if crate::transform::identity(&ops) && still::compact_crop(&color)? {
        raw.clean_aperture = color.clean_aperture;
        Transform::default()
    } else {
        return Ok(None);
    };
    let staged = with_tile(&raw, threads, None, |pic| -> Result<_> {
        let view = pic.view();
        let signal = view.source_color();
        let profile = checked_profile(&color, signal, options, Some(observer))?;
        still::Staged::new(
            pic,
            view.width() as usize,
            view.height() as usize,
            layout,
            heif_pixels::source_color(profile, signal),
        )
    })??;
    Ok(Some(staged.expand(true)?.into_rgb()))
}

fn borrowable(item: &PrimaryItem<'_>, process: bool) -> bool {
    if !process || item.clean_aperture.is_none() {
        return true;
    }
    #[cfg(heif_av1)]
    return false;
    // An origin aligned to 4:2:0 is also valid for 4:2:2 and 4:4:4.
    // Unaligned or fractional apertures retain planar crop semantics.
    #[cfg(not(heif_av1))]
    crate::aperture::Area::from_item(item, crate::Format::I420).is_ok()
}

fn decode_child(
    item: &PrimaryItem<'_>,
    threads: u32,
    ops: &[heif_core::Orientation],
    crop: usize,
    options: ItemPlaneOptions,
    observer: Option<&dyn GridProgress>,
) -> Result<PlanarImage> {
    let mut raw = item.coded_view();
    raw.color = None;
    let aperture = if !options.ignore_transformations {
        item.clean_aperture
    } else {
        None
    };
    let (image, transposed) = with_tile(&raw, threads, None, |pic| -> Result<_> {
        let view = pic.view();
        if aperture.is_none() {
            if let Some(turned) = crate::grid::chroma::transpose_420(pic, &view, ops)? {
                return Ok((turned, true));
            }
        }
        Ok((view.to_planar()?, false))
    })??;
    let profile = checked_profile(item, image.source_color, options, observer)?;
    let remaining = if transposed { &[][..] } else { ops };
    planar::transform(image, remaining, aperture, crop, profile)
}

fn checked_profile(
    item: &PrimaryItem<'_>,
    signal: heif_core::Nclx,
    options: ItemPlaneOptions,
    observer: Option<&dyn GridProgress>,
) -> Result<Option<heif_core::Nclx>> {
    // The libde265 plugin checks the VUI *before* a colr property can
    // override it. The dav1d new_decoder2 path does not enforce this check.
    if let Some(events) = observer {
        events.color_signal(signal);
    }
    if options.strict {
        crate::grid::validate_signal(signal)?;
    }
    let mut profile = item.color;
    if options.autocorrect && signal.full_range {
        if let Some(p) = &mut profile {
            p.full_range = true;
        }
    }
    Ok(profile)
}

fn grid_pair(
    index: &ImageIndex<'_>,
    id: u32,
    threads: u32,
    options: ItemPlaneOptions,
    mut progress: Observer<'_>,
    observed: Option<Observed<'_>>,
    libheif: bool,
) -> Result<(PlanarImage, Option<PlanarImage>, bool)> {
    let process = !options.ignore_transformations;
    let mut grid = if libheif
        && id == index.primary_id()
        && index.item(id).is_some_and(|i| &i.kind == b"grid")
    {
        // Ordinary C image reads allow conflicting tile colr. The ISO
        // gain-map visitor still requires identical AV1 configurations.
        index.grid()
    } else {
        index.selected_grid(id)
    }
    .map_err(Container)?;
    // A standalone AVIF alpha Grid may reference exactly the same colour
    // tiles as its master. Its single pixi channel describes coverage, not
    // the coded plane count. Preserve the decoded colour on direct access.
    #[cfg(heif_av1)]
    if id != index.primary_id()
        && grid.pixel_depths.is_some_and(|p| p.len() == 1)
        && index
            .item(index.primary_id())
            .is_some_and(|i| &i.kind == b"grid")
        && index
            .alpha_image_id(index.primary_id())
            .map_err(Container)?
            == Some(id)
        && index
            .references()
            .filter(|r| r.from == index.primary_id() && &r.kind == b"dimg")
            .map(|r| r.to)
            .eq(grid.tiles.iter().map(|t| t.id))
    {
        crate::avif_alpha::shared_tiles(&index.grid().map_err(Container)?, &mut grid)?;
    }
    if !process {
        // A Grid still places tiles at multiples of the tile handle's
        // *display* dimensions. Suppress the parent's transforms but
        // retain the child slot dimensions for placement (grid.cc).
        grid.orientation.clear();
        grid.clean_aperture = None;
        grid.crop_index = 0;
    }
    let mask = if grid.has_alpha {
        let (alpha, shared) = alpha_grid::resolve(index, &grid, process)?;
        if !shared && grid_format(&alpha)?.plane_count() != 1 {
            return Err(Unsupported("alpha dimensions or sampling"));
        }
        grid.has_alpha = false;
        Some((alpha, shared))
    } else {
        None
    };
    let mut render = |grid: &Grid<'_>| {
        let observer = if index.item(grid.id).is_some_and(|i| &i.kind == b"grid") {
            if let Some(observed) = observed {
                Progress::Shared(observed)
            } else {
                Progress::Serial(
                    progress
                        .as_mut()
                        .map(|f| &mut **f as &mut dyn FnMut(usize, usize) -> bool),
                )
            }
        } else {
            Progress::Serial(None)
        };
        render_grid(grid, threads, options, observer, libheif)
    };
    let color = render(&grid)?;
    let alpha = if let Some((a, shared)) = mask {
        // Per-tile masks form a synthetic canvas with their master's ID.
        // libheif reports one progress step per real Grid, even when each
        // colour child has its own Alpha. Only an independent Alpha Grid
        // should begin a second sequence of C callbacks and cancel polls.
        let plane = if observed.is_some() && a.id == grid.id {
            render_grid(&a, threads, options, Progress::Serial(None), libheif)?
        } else {
            render(&a)?
        };
        // An AVIF coverage grid may explicitly reuse the exact same
        // colour tiles, including 4:4:4. Only their Y samples are coverage.
        Some(if shared { plane.into_luma()? } else { plane })
    } else {
        None
    };
    Ok((
        color,
        alpha,
        id == index.primary_id() && alpha_grid::premultiplied(index),
    ))
}

fn render_grid(
    grid: &Grid<'_>,
    threads: u32,
    options: ItemPlaneOptions,
    observer: Progress<'_>,
    libheif: bool,
) -> Result<PlanarImage> {
    let process = !options.ignore_transformations;
    let (w, h) = grid.tile_dimensions().map_err(Container)?;
    let events = match &observer {
        Progress::Shared(o) => Some(o.events),
        Progress::Serial(_) => None,
    };
    planar::assemble_with_progress(
        grid,
        threads,
        None,
        observer,
        libheif.then_some(options),
        |i, _| {
            let (ops, crop) = if process {
                (grid.tile_orientation(i), grid.tile_crop_index(i))
            } else {
                (&[][..], 0)
            };
            let item = &grid.tiles[i];
            let image = match events.and_then(|e| e.external_tile(i, item)) {
                Some(Ok(raw)) => {
                    let profile = checked_profile(item, raw.source_color, options, None)?;
                    let aperture = if process { item.clean_aperture } else { None };
                    planar::transform(raw, ops, aperture, crop, profile)?
                }
                Some(Err(heif_pixels::TileFailure::Skip)) => {
                    return Err(Invalid("skipped plugin tile"));
                }
                Some(Err(heif_pixels::TileFailure::Limit)) => return Err(DecodeError::Limit),
                Some(Err(heif_pixels::TileFailure::Abort)) => {
                    return Err(Invalid("grid plugin failed"));
                }
                None if !options.autocorrect && !options.strict && process => {
                    return planar::child(grid, i, None);
                }
                None => decode_child(item, 1, ops, crop, options, None)?,
            };
            if process || (image.width, image.height) == (w, h) {
                return Ok(image);
            }
            // Drop only trailing padding that would overlap the next
            // tile. Never use an untransformed tile to fill a larger slot.
            let right = image
                .width
                .checked_sub(w)
                .ok_or(Invalid("raw tile width"))?;
            let bottom = image
                .height
                .checked_sub(h)
                .ok_or(Invalid("raw tile height"))?;
            Ok(image.crop(0, right, 0, bottom)?)
        },
    )
}

/// Decode the stored extent of one item without attaching its auxiliary.
/// A tile spanning an entire grid skips the *root* aperture, but the child
/// transforms still determine how adjacent cells align. The C caller applies
/// rotation and mirror separately to color and coverage before joining them.
#[doc(hidden)]
pub fn decode_tile_canvas(
    data: &[u8],
    id: u32,
    threads: u32,
    options: ItemPlaneOptions,
    observer: &dyn GridProgress,
) -> Result<PlanarImage> {
    let index = alpha_index(data, threads)?;
    let kind = index.item(id).ok_or(Invalid("image item"))?.kind;
    if &kind == b"grid" {
        let mut grid = index.selected_grid(id).map_err(Container)?;
        if grid.has_alpha && index.alpha_image_id(id).map_err(Container)?.is_none() {
            return Err(Unsupported("per-tile coverage in independent canvas"));
        }
        grid.has_alpha = false;
        grid.orientation.clear();
        grid.clean_aperture = None;
        grid.crop_index = 0;
        let progress = if observer.has_progress() {
            Progress::Shared(Observed {
                events: observer,
                workers: observer.workers().min(64),
                options,
            })
        } else {
            Progress::Serial(None)
        };
        return render_grid(&grid, threads, options, progress, true);
    }
    let expected = if cfg!(heif_av1) { b"av01" } else { b"hvc1" };
    if &kind != expected {
        return Err(Unsupported("tile canvas codec"));
    }
    let item = index.resolve(id).map_err(Container)?;
    decode_child(
        &item,
        threads,
        &[],
        0,
        ItemPlaneOptions {
            ignore_transformations: true,
            ..options
        },
        (id == index.primary_id()).then_some(observer),
    )
}
