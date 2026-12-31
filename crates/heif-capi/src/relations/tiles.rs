// SPDX-License-Identifier: LGPL-3.0-or-later
//! Tile coordinates follow the displayed grid unless transformations are
//! disabled. The public offsets include inclusive clap endpoints; they
//! describe a shifted tile lattice and are not a crop of the decoded tile.
use super::Tiling;
use crate::{
    Error, Failure, NULL,
    context::Handle,
    decode::output::{self, Native},
    error, guarded,
    image::{Image, background, heif_decode_image},
    options::{Options, Settings},
};
use heif_core::{ImageIndex, Orientation, grid_crop};
use heif_pixels::PlanarImage;
use std::ffi::c_int;

const OUTSIDE: Error = error(5, 0, c"Grid tile index out of range");
const RAW_OUTSIDE: Error = error(5, 2006, c"Tile position is outside of the image tiling.");

/// The first child supplies a grid's tile dimensions after its own transforms,
/// even when the caller requests the untransformed parent layout.
pub(super) struct Grid {
    pub(super) layout: Tiling,
    ids: Vec<u32>,
    identity: Option<u32>,
}

impl Grid {
    pub(super) fn read(h: &Handle) -> Result<Self, Error> {
        let index = ImageIndex::parse_for_libheif(h.bytes()).map_err(Failure::from)?;
        let id = h.info.id;
        let mut layout = Tiling {
            version: 1,
            num_columns: 1,
            num_rows: 1,
            tile_width: h.info.ispe_width,
            tile_height: h.info.ispe_height,
            image_width: h.info.ispe_width,
            image_height: h.info.ispe_height,
            ..Tiling::default()
        };
        let kind = index.item(id).ok_or(Failure::NoItem)?.kind;
        if &kind == b"tili" {
            let tiled = index.tiled_layout(id).map_err(Failure::from)?;
            h.limits()
                .check_tiles(tiled.tile_count().map_err(Failure::from)?, 1)?;
            let n = tiled.extra_dimensions.len();
            layout.number_of_extra_dimensions = n as u8;
            layout.extra_dimension_size[..n].copy_from_slice(&tiled.extra_dimensions);
            layout.version = 0;
            layout.num_columns = tiled.columns;
            layout.num_rows = tiled.rows;
            layout.tile_width = tiled.template.width;
            layout.tile_height = tiled.template.height;
        }
        if &kind == b"unci" {
            let (cols, rows) = index
                .resolve(id)
                .and_then(|i| i.uncompressed_raster().uncompressed_tiling())
                .map_err(Failure::from)?;
            layout.num_columns = cols;
            layout.num_rows = rows;
            layout.tile_width /= cols;
            layout.tile_height /= rows;
        }
        if &kind != b"grid" {
            // A tile of an identity omits only its own aperture. Decode
            // its input normally, preserving all of that input's transforms.
            let identity = if &kind == b"iden" {
                let mut targets = index
                    .references()
                    .filter(|r| r.from == id && &r.kind == b"dimg");
                let target = targets.next().ok_or(Failure::Invalid)?.to;
                if targets.next().is_some() || target == id {
                    return Err(Failure::Invalid.into());
                }
                Some(target)
            } else {
                None
            };
            return Ok(Self {
                layout,
                ids: Vec::new(),
                identity,
            });
        }
        let spec = index.raw_item_data(id, 12).map_err(Failure::from)?;
        let (w, hgt) = match &*spec {
            [0, f, _, _, a, b, c, d] if f & 1 == 0 => (
                u16::from_be_bytes([*a, *b]) as u32,
                u16::from_be_bytes([*c, *d]) as u32,
            ),
            [0, f, _, _, a, b, c, d, e, g, i, j] if f & 1 == 1 => (
                u32::from_be_bytes([*a, *b, *c, *d]),
                u32::from_be_bytes([*e, *g, *i, *j]),
            ),
            _ => return Err(Failure::Invalid.into()),
        };
        layout.version = 0;
        layout.num_columns = u32::from(spec[3]) + 1;
        layout.num_rows = u32::from(spec[2]) + 1;
        layout.image_width = w;
        layout.image_height = hgt;
        let ids: Vec<_> = index
            .references()
            .filter(|r| &r.kind == b"dimg" && r.from == id)
            .map(|r| r.to)
            .collect();
        if ids.len() != (layout.num_columns * layout.num_rows) as usize {
            return Err(Failure::Invalid.into());
        }
        if index.item(ids[0]).is_none() {
            // Missing tiles still have coordinates. Defer the specific
            // missing-image diagnostic until after bounds checking.
            layout.tile_width = w.div_ceil(layout.num_columns);
            layout.tile_height = hgt.div_ceil(layout.num_rows);
        } else {
            let first = h.related(ids[0])?;
            layout.tile_width = first.info.width;
            layout.tile_height = first.info.height;
        }
        Ok(Self {
            layout,
            ids,
            identity: None,
        })
    }

    fn separate_alpha(&self, h: &Handle) -> Result<Option<(Handle, Grid)>, Error> {
        if !h.info.alpha {
            return Ok(None);
        }
        let index = ImageIndex::parse(h.bytes()).map_err(Failure::from)?;
        let Some(id) = index.alpha_image_id(h.info.id).map_err(Failure::from)? else {
            return Ok(None);
        };
        let alpha = h.related(id)?;
        let layout = Self::read(&alpha)?;
        Ok(Some((alpha, layout)))
    }

    fn collapse(&mut self) {
        self.ids.clear();
        self.layout.num_columns = 1;
        self.layout.num_rows = 1;
        self.layout.tile_width = self.layout.image_width;
        self.layout.tile_height = self.layout.image_height;
    }

    fn differs(&self, alpha: &Grid) -> bool {
        let a = self.layout;
        let b = alpha.layout;
        let scaled = |x: u32, y: u32| u64::from(x) * u64::from(y);
        a.num_columns != b.num_columns
            || a.num_rows != b.num_rows
            || scaled(a.tile_width, b.image_width) != scaled(b.tile_width, a.image_width)
            || scaled(a.tile_height, b.image_height) != scaled(b.tile_height, a.image_height)
    }

    fn id(&self, geometry: &Geometry, x: u32, y: u32) -> Result<u32, Error> {
        if self.ids.is_empty() {
            return Err(error(5, 0, c"Image is no grid image"));
        }
        let i = geometry.original_index(x, y)?;
        self.ids.get(i).copied().ok_or(OUTSIDE)
    }
}

struct Geometry {
    layout: Tiling,
    ops: Vec<Orientation>,
    crop: bool,
}

impl Geometry {
    fn new(h: &Handle, mut t: Tiling, process: bool) -> Result<Self, Error> {
        let mut ops = Vec::new();
        let mut crop = false;
        if process {
            let mut sides = [
                0,
                0,
                t.image_width.checked_rem(t.tile_width).unwrap_or_default(),
                t.image_height
                    .checked_rem(t.tile_height)
                    .unwrap_or_default(),
            ];
            for p in crate::metadata::properties(h.bytes(), h.info.id) {
                let last = || p.payload.first().copied().ok_or(Failure::Invalid);
                match &p.kind {
                    b"irot" => {
                        let turn = last()? & 3;
                        if turn % 2 == 1 {
                            std::mem::swap(&mut t.tile_width, &mut t.tile_height);
                            std::mem::swap(&mut t.num_columns, &mut t.num_rows);
                            std::mem::swap(&mut t.image_width, &mut t.image_height);
                        }
                        sides.rotate_left(turn.into());
                        ops.push(Orientation::Rotate(turn));
                    }
                    b"imir" => {
                        let axis = last()? & 1;
                        if axis == 0 {
                            sides.swap(1, 3)
                        } else {
                            sides.swap(0, 2)
                        }
                        ops.push(Orientation::Mirror(axis));
                    }
                    b"clap" => {
                        let (x, y, w, height) = grid_crop(t.image_width, t.image_height, p.payload)
                            .map_err(|_| error(2, 120, c"Invalid clean aperture"))?;
                        for (side, n) in sides.iter_mut().zip([x, y, x + w - 1, y + height - 1]) {
                            *side = side.checked_add(n).ok_or(Failure::Limit)?;
                        }
                        crop = true;
                    }
                    b"iscl" => return Err(Failure::UnsupportedFeature.into()),
                    _ => {}
                }
            }
            t.left_offset = sides[0];
            t.top_offset = sides[1];
        }
        Ok(Self {
            layout: t,
            ops,
            crop,
        })
    }

    fn original_index(&self, mut x: u32, mut y: u32) -> Result<usize, Error> {
        let (mut w, mut h) = (self.layout.num_columns, self.layout.num_rows);
        if x >= w || y >= h {
            return Err(OUTSIDE);
        }
        for &op in self.ops.iter().rev() {
            match op {
                Orientation::Rotate(turn) => {
                    for _ in 0..turn {
                        (x, y) = (h - 1 - y, x);
                        (w, h) = (h, w);
                    }
                }
                Orientation::Mirror(0) => y = h - 1 - y,
                Orientation::Mirror(_) => x = w - 1 - x,
            }
        }
        Ok((y * w + x) as usize)
    }
}

#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn heif_image_handle_get_image_tiling(
    h: *const Handle,
    process: c_int,
    out: *mut Tiling,
) -> Error {
    guarded(|| {
        if out.is_null() {
            return Err(NULL);
        }
        // SAFETY: caller supplies a live handle and one writable tiling.
        let h = unsafe { h.as_ref() }.ok_or(NULL)?;
        #[cfg(feature = "experimental-images")]
        if let Some(tiling) = h.preview_tiling() {
            // SAFETY: out has been checked and the pending layout was validated on creation.
            unsafe { out.write(tiling) };
            return Ok(());
        }
        let mut grid = Grid::read(h)?;
        if grid
            .separate_alpha(h)?
            .is_some_and(|(_, a)| grid.differs(&a))
        {
            grid.collapse();
        }
        let t = grid.layout;
        // SAFETY: match the original's publication of the raw layout even
        // if its tile exceeds the context's per-image pixel budget.
        unsafe { out.write(t) };
        h.limits().check_pixels(t.tile_width, t.tile_height)?;
        if process != 0 {
            let display = Geometry::new(h, t, true)?;
            // SAFETY: same writable result as above.
            unsafe { out.write(display.layout) };
        }
        Ok(())
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_image_handle_get_grid_image_tile_id(
    h: *const Handle,
    process: c_int,
    x: u32,
    y: u32,
    out: *mut u32,
) -> Error {
    guarded(|| {
        if out.is_null() {
            return Err(NULL);
        }
        // SAFETY: caller retains the image handle.
        let h = unsafe { h.as_ref() }.ok_or(NULL)?;
        let grid = Grid::read(h)?;
        let geometry = Geometry::new(h, grid.layout, process != 0)?;
        // ID lookup uses the color grid even if independent alpha makes
        // decode_image_tile expose a single whole-image tile.
        let id = grid.id(&geometry, x, y)?;
        // SAFETY: caller supplied one writable ID.
        unsafe { out.write(id) };
        Ok(())
    })
}

pub(super) fn visit_child<T>(
    h: &Handle,
    data: &[u8],
    settings: &Settings,
    consume: impl FnOnce(
        heif_pixels::PlaneView<'_>,
        Option<heif_pixels::PlaneView<'_>>,
        bool,
    ) -> Result<T, Failure>,
) -> Result<T, Failure> {
    let threads = h.threads(settings.codec_threads);
    let options = settings.plane_options();
    let observer = settings.progress_observer();
    match h.info.decoder() {
        "dav1d" => heif_avif::with_item_planes_observed(
            data, h.info.id, threads, options, &observer, consume,
        )?,
        _ => heif_heic::with_item_planes_observed(
            data, h.info.id, threads, options, &observer, consume,
        )?,
    }
}

fn planar(
    h: &Handle,
    data: &[u8],
    settings: &Settings,
    canvas: bool,
    ops: &[Orientation],
) -> Result<(PlanarImage, Option<PlanarImage>), Failure> {
    let threads = h.threads(settings.codec_threads);
    let options = settings.plane_options();
    let observer = settings.progress_observer();
    if canvas {
        let image = match h.info.decoder() {
            "dav1d" => heif_avif::decode_tile_canvas(data, h.info.id, threads, options, &observer)?,
            _ => heif_heic::decode_tile_canvas(data, h.info.id, threads, options, &observer)?,
        };
        return Ok((heif_heic::orient_tile(image, ops, h.info.profile)?, None));
    }
    let consume =
        |color: heif_pixels::PlaneView<'_>, mask: Option<heif_pixels::PlaneView<'_>>, _prem| {
            Ok::<_, Failure>((color.to_planar()?, mask.map(|a| a.to_planar()).transpose()?))
        };
    let (color, mask) = visit_child(h, data, settings, consume)?;
    let color = heif_heic::orient_tile(color, ops, h.info.profile)?;
    let mask = mask
        .map(|p| heif_heic::orient_tile(p, ops, None))
        .transpose()?;
    Ok((color, mask))
}

fn decode(
    h: &Handle,
    grid: &Grid,
    geom: &Geometry,
    settings: &Settings,
    position: (u32, u32),
    axes: Option<&[u32]>,
    chroma: i32,
) -> Result<(PlanarImage, Option<PlanarImage>, crate::limits::Reservation), Error> {
    let (x, y) = position;
    let solo = grid.ids.is_empty();
    let child;
    let tile = if let Some(id) = grid.identity {
        child = h.related(id)?;
        &child
    } else if solo {
        h
    } else {
        child = h.related(grid.id(geom, x, y)?)?;
        &child
    };
    // A Grid has a single plane layout. Validate the selected slot against
    // its reference tile, without forcing a decode of unrelated siblings.
    if let Some(&first) = grid.ids.first() {
        if first != tile.info.id {
            let reference = h.related(first)?;
            if reference.info.preferred.1 != tile.info.preferred.1 {
                return Err(Failure::MixedGrid.into());
            }
            if reference.info.luma != tile.info.luma {
                return Err(Failure::Invalid.into());
            }
        }
    }
    let data = tile.decode_data()?;
    let mut shape = tile.info.clone();
    shape.width = geom.layout.tile_width;
    shape.height = geom.layout.tile_height;
    shape.alpha |= h.info.alpha;
    if h.info.tiled {
        shape.ispe_width = grid.layout.tile_width;
        shape.ispe_height = grid.layout.tile_height;
        let reservation = h.limits().reserve_decode(&shape, chroma, &data)?;
        let i = geom.original_index(x, y)? as u32;
        let col = i % grid.layout.num_columns;
        let row = i / grid.layout.num_columns;
        let item = ImageIndex::parse(&data)
            .and_then(|index| match axes {
                Some(coords) => index.tiled_item_at(h.info.id, col, row, coords),
                None => index.tiled_item(h.info.id, col, row),
            })
            .map_err(Failure::from)?;
        h.limits().check_tile_packet(&item)?;
        let threads = h.threads(settings.codec_threads);
        let options = settings.plane_options();
        let observer = settings.progress_observer();
        let raw = match h.info.decoder() {
            "dav1d" => heif_avif::decode_tiled_packet(&item, threads, options, &observer)
                .map_err(Failure::from)?,
            _ => heif_heic::decode_tiled_packet(&item, threads, options, &observer)
                .map_err(Failure::from)?,
        };
        let color =
            heif_heic::orient_tile(raw, &geom.ops, h.info.profile).map_err(Failure::from)?;
        if (color.width, color.height) != (shape.width, shape.height) {
            return Err(Failure::ImageSize.into());
        }
        return Ok((color, None, reservation));
    }
    let reservation = h.limits().reserve_decode(&shape, chroma, &data)?;
    let canvas = solo && (h.info.coded || grid.layout.version == 0);
    let (color, mask) = if solo
        && grid.layout.version == 0
        && ImageIndex::parse(&data)
            .map_err(Failure::from)?
            .is_nested_derived(h.info.id)
    {
        let plane = super::nested::assemble(h, &data, settings)?;
        (
            heif_heic::orient_tile(plane, &geom.ops, h.info.profile).map_err(Failure::from)?,
            None,
        )
    } else {
        planar(tile, &data, settings, canvas, &geom.ops)?
    };
    // The grid advertises its first child's displayed tile extent even when
    // ignoring transforms. A raw child that still contains codec padding
    // must fail the size check, never expose pixels outside that extent.
    if (color.width, color.height) != (shape.width, shape.height) {
        return Err(error(
            2,
            129,
            c"Decoded image does not have the size signaled in the file.",
        ));
    }
    Ok((color, mask, reservation))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_image_handle_decode_image_tile(
    h: *const Handle,
    out: *mut *mut Image,
    colorspace: c_int,
    chroma: c_int,
    options: *const Options,
    x: u32,
    y: u32,
) -> Error {
    // SAFETY: The regular API selects the zero slice with its original pointer contract.
    unsafe { decode_tile(h, out, colorspace, chroma, options, (x, y), None) }
}

#[cfg(feature = "experimental-images")]
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_rs_image_handle_decode_image_tile_at(
    h: *const Handle,
    out: *mut *mut Image,
    colorspace: c_int,
    chroma: c_int,
    options: *const Options,
    x: u32,
    y: u32,
    coordinates: *const u32,
    count: usize,
) -> Error {
    // SAFETY: The caller supplies a live handle, writable slot, optional
    // versioned options and count coordinate words for this call.
    unsafe {
        decode_tile(
            h,
            out,
            colorspace,
            chroma,
            options,
            (x, y),
            Some((coordinates, count)),
        )
    }
}

unsafe fn decode_tile(
    h: *const Handle,
    out: *mut *mut Image,
    colorspace: c_int,
    chroma: c_int,
    options: *const Options,
    (x, y): (u32, u32),
    coordinates: Option<(*const u32, usize)>,
) -> Error {
    guarded(|| {
        if out.is_null() {
            return Err(NULL);
        }
        // SAFETY: the output is a caller-supplied writable slot.
        unsafe { out.write(std::ptr::null_mut()) };
        // SAFETY: caller retains the handle and optional versioned options.
        let h = unsafe { h.as_ref() }.ok_or(NULL)?;
        let axes = if let Some((p, n)) = coordinates {
            if !h.info.tiled || n > 8 {
                return Err(RAW_OUTSIDE);
            }
            // SAFETY: caller supplies n initialized coordinates.
            Some(unsafe { crate::ffi::array(p, n) }?)
        } else {
            None
        };
        let axes = axes.as_deref();
        if !h.info.unci {
            h.require_decoder()?;
        }
        // SAFETY: the optional input is readable through its declared version.
        let mut settings =
            unsafe { Settings::read(options, h.info.decoder(), h.info.alpha, h.decoder_bound()) }?;
        settings.grid_threads = h.grid_threads();
        settings.budget = Some(h.limits().clone());
        if h.info.unci && !h.info.composite {
            h.limits().check_area(&h.info)?;
            let image = crate::image::unci::decode(h, colorspace, chroma, Some((x, y)), &settings)?;
            // SAFETY: the non-null output slot receives one owned image.
            unsafe { out.write(crate::ffi::owned(image)) }
            return Ok(());
        }
        let process = !settings.ignore_transformations;
        let mut grid = Grid::read(h)?;
        if let Some(coords) = axes {
            let dims = &grid.layout.extra_dimension_size
                [..usize::from(grid.layout.number_of_extra_dimensions)];
            if coords.len() != dims.len() || coords.iter().zip(dims).any(|(p, n)| p >= n) {
                return Err(RAW_OUTSIDE);
            }
        }
        let mut alpha = grid.separate_alpha(h)?;
        if let Some((_, plane)) = &mut alpha {
            if grid.differs(plane) {
                if (x, y) != (0, 0) {
                    return Err(RAW_OUTSIDE);
                }
                grid.collapse();
                plane.collapse();
            }
        }
        let geom = Geometry::new(h, grid.layout, process)?;
        if !process && (x >= geom.layout.num_columns || y >= geom.layout.num_rows) {
            return Err(RAW_OUTSIDE);
        }
        let position = geom.original_index(x, y)?;
        if h.info.composite || h.info.mask {
            let tile = grid.ids.get(position).copied();
            let image = crate::composite::tile(
                h,
                &settings,
                colorspace,
                chroma,
                tile,
                (
                    position as u32 % grid.layout.num_columns,
                    position as u32 / grid.layout.num_columns,
                ),
                grid.layout,
                &geom.ops,
            )?;
            // SAFETY: out is a live, checked output slot.
            unsafe { out.write(crate::ffi::owned(image)) }
            return Ok(());
        }
        if !h.info.tiled
            && grid.ids.is_empty()
            && grid.identity.is_none()
            && !geom.crop
            && alpha.is_none()
        {
            // SAFETY: a normal image without clap has the same visible
            // pixels as its only tile. Preserve the usual image lifetime.
            let result = unsafe { heif_decode_image(h, out, colorspace, chroma, options) };
            return if result.code == 0 {
                Ok(())
            } else {
                Err(result)
            };
        }
        let bg = background::requested(&settings, colorspace, chroma)?;
        let (color, mut mask, reservation) =
            decode(h, &grid, &geom, &settings, (x, y), axes, chroma)?;
        if let Some((aux, plane)) = alpha {
            let layout = Geometry::new(&aux, plane.layout, process)?;
            let (image, _, _charge) = decode(&aux, &plane, &layout, &settings, (x, y), axes, 0)?;
            mask = Some(
                if (color.width, color.height) == (image.width, image.height) {
                    image
                } else {
                    image
                        .scale(color.width, color.height)
                        .map_err(Failure::from)?
                },
            );
        }
        let color = Native::new(color);
        let mask = mask.map(Native::new);
        let mask = mask.as_ref().map(|a| a.view().luma());
        let output = if let Some(bg) = bg {
            background::render(
                color.view(),
                mask,
                h.info.premultiplied,
                chroma,
                bg,
                &settings,
            )?
        } else {
            output::render(
                color.view(),
                mask,
                h.info.premultiplied,
                colorspace,
                chroma,
                &settings,
                false,
            )?
        };
        let mut image = Image::new(output)?;
        image.set_profiles(h)?;
        image._reservation = Some(reservation.into_image());
        image.warnings = crate::warnings::collect(h, &settings)?;
        h.bind_decoder();
        // SAFETY: caller provided one writable slot for the owned image.
        unsafe { out.write(Box::into_raw(Box::new(image))) };
        Ok(())
    })
}
