// SPDX-License-Identifier: LGPL-3.0-or-later
//! Row-major references are independent of the order in which packets arrive.
use super::{
    Collection, Context, Encoder, EncodingOptions, Error, Failure, Handle, INVALID, Image, Item,
    NULL, Nclx, Ordering, Properties, error, guarded, orientation, output_profile, packets,
};
use crate::{decode::Info, limits::Budget, metadata::properties, options::Color};
use heif_core::{ImageIndex, MAX_OVERLAY_LAYERS, OverlayLayer};
use std::{mem::MaybeUninit, ptr, sync::Arc};

type Destination<'a> = Option<&'a mut MaybeUninit<*mut Handle>>;
fn deliver(out: Destination<'_>, handle: Handle) {
    if let Some(out) = out {
        out.write(Box::into_raw(Box::new(handle)));
    }
}

fn count(cols: u32, rows: u32) -> Result<usize, Error> {
    if cols == 0 || rows == 0 {
        return Err(INVALID);
    }
    if cols.max(rows) > 65535 {
        return Err(error(5, 129, c"Grid dimension is too large"));
    }
    if cols * rows > 65535 {
        return Err(error(5, 0, c"Too many grid tiles"));
    }
    // The descriptor contains two 8-bit minus-one fields.
    if cols.max(rows) > 256 || cols * rows >= 1000 {
        return Err(Failure::Limit.into());
    }
    Ok((cols * rows) as usize)
}

fn pixels(data: &[u8], id: u32) -> Result<Vec<u8>, Error> {
    properties(data, id)
        .into_iter()
        .find(|p| p.kind == *b"pixi")
        .map(|p| p.payload.to_vec())
        .ok_or(INVALID)
}

#[derive(PartialEq)]
struct Format {
    size: (u32, u32),
    codec: i32,
    chroma: &'static str,
    pixi: Vec<u8>,
    alpha: Option<(bool, Vec<u8>)>,
    color: Option<Nclx>,
}

// Retain values only. The caller may free both the options and the profile
// before submitting the first tile.
struct Settings {
    alpha: u8,
    both: u8,
    no_nclx: u8,
    conversion: Color,
    nclx: Option<Nclx>,
    orientation: i32,
}

impl Settings {
    unsafe fn copy(input: *const EncodingOptions) -> Result<Self, Error> {
        let mut o = EncodingOptions::default();
        // SAFETY: input is null or a supported versioned prefix.
        unsafe {
            super::options::heif_encoding_options_copy(&mut o, input);
        }
        orientation(&o)?;
        Ok(Self {
            alpha: o.save_alpha,
            both: o.save_both,
            no_nclx: o.no_nclx,
            conversion: o.color_conversion_options,
            orientation: o.image_orientation,
            // SAFETY: borrow the caller's profile only during initialization.
            nclx: unsafe { output_profile(&o) },
        })
    }
}

#[cfg(feature = "experimental-images")]
#[derive(Clone, Copy)]
struct TiledDraft {
    fields: heif_core::TiledFields,
    axes: u8,
    dimensions: [u32; 8],
    size: (u32, u32),
    format: i32,
}

pub(crate) struct GridDraft {
    collection: Collection,
    size: (u32, u32),
    columns: u32,
    rows: u32,
    incremental: bool,
    orient_canvas: bool,
    #[cfg(feature = "experimental-images")]
    tiled: Option<TiledDraft>,
    settings: Settings,
    ids: Vec<u32>,
    filled: usize,
    format: Option<Format>,
    encoded: Vec<Arc<Item>>,
    raw: Vec<Vec<u8>>,
    bytes: usize,
    extras: Properties,
}

impl GridDraft {
    #[cfg(feature = "experimental-images")]
    pub(crate) fn preview_tiling(&self) -> Option<crate::relations::Tiling> {
        let t = self.tiled?;
        Some(crate::relations::Tiling {
            num_columns: self.columns,
            num_rows: self.rows,
            tile_width: t.size.0,
            tile_height: t.size.1,
            image_width: self.size.0,
            image_height: self.size.1,
            number_of_extra_dimensions: t.axes,
            extra_dimension_size: t.dimensions,
            ..Default::default()
        })
    }

    fn new(
        ctx: &Context,
        size: (u32, u32),
        columns: u32,
        rows: u32,
        settings: Settings,
        incremental: bool,
    ) -> Result<Self, Error> {
        let n = count(columns, rows)?;
        if size.0 == 0 || size.1 == 0 {
            return Err(INVALID);
        }
        ctx.limits.check_pixels(size.0, size.1)?;
        if size.0.max(size.1) > 65535 {
            return Err(Failure::Limit.into());
        }
        let collection = ctx.collection()?;
        if collection.next_id() as usize + n > 1000 {
            return Err(Failure::Limit.into());
        }
        Ok(Self {
            collection,
            size,
            columns,
            rows,
            settings,
            incremental,
            orient_canvas: incremental,
            #[cfg(feature = "experimental-images")]
            tiled: None,
            ids: vec![0; n],
            filled: 0,
            format: None,
            encoded: vec![],
            raw: vec![],
            bytes: 0,
            extras: vec![],
        })
    }

    // A normal grid has no declared tile size. If the first tile already
    // covers the canvas when repeated, retain the full-packet interpretation.
    // Otherwise only a final column/row can determine the missing dimension.
    fn tile_size(&self, x: u32, y: u32, img: &Image) -> Result<(u32, u32), Error> {
        let size = self.format.as_ref().map(|f| f.size);
        #[cfg(feature = "experimental-images")]
        let size = self.tiled.map(|t| t.size).or(size);
        let axis = |n: u32, extent: u32, i: u32, samples: u32, expected: Option<u32>| {
            if i >= n || samples == 0 {
                return Err(INVALID);
            }
            let nominal = match expected {
                Some(value) => value,
                None if (extent - 1) / samples == n - 1 => samples,
                None if n > 1
                    && i == n - 1
                    && samples < extent
                    && (extent - samples) % (n - 1) == 0 =>
                {
                    (extent - samples) / (n - 1)
                }
                None => return Err(INVALID),
            };
            if nominal == 0
                || (extent - 1) / nominal != n - 1
                || (samples != nominal && samples != nominal.min(extent - i * nominal))
            {
                return Err(INVALID);
            }
            Ok(nominal)
        };
        Ok((
            axis(self.columns, self.size.0, x, img.width, size.map(|s| s.0))?,
            axis(self.rows, self.size.1, y, img.height, size.map(|s| s.1))?,
        ))
    }

    fn push_visible(
        &mut self,
        x: u32,
        y: u32,
        img: &Image,
        enc: &Encoder,
        limits: &Arc<Budget>,
        coordinates: Option<&[u32]>,
    ) -> Result<usize, Error> {
        if x >= self.columns || y >= self.rows {
            return Err(INVALID);
        }
        let slot = match coordinates {
            None => (y * self.columns + x) as usize,
            #[cfg(feature = "experimental-images")]
            Some(axes) => {
                let tile = self.tiled.ok_or(INVALID)?;
                heif_core::TiledLayout::entry_index(
                    self.columns,
                    self.rows,
                    &tile.dimensions[..usize::from(tile.axes)],
                    x,
                    y,
                    axes,
                )
                .map_err(|_| INVALID)? as usize
            }
            #[cfg(not(feature = "experimental-images"))]
            Some(_) => return Err(crate::UNSUPPORTED),
        };
        if self.ids.get(slot) != Some(&0) {
            return Err(INVALID);
        }
        let padded;
        let mut input = img;
        if matches!(enc.format, 1 | 4) {
            let size = self.tile_size(x, y, img)?;
            if size != (img.width, img.height) {
                if size.0.max(size.1) > 65535 {
                    return Err(Failure::Limit.into());
                }
                limits.check_pixels(size.0, size.1)?;
                padded = img.padded_tile(size, limits)?;
                input = &padded;
            }
        }
        self.push(slot, input, enc)?;
        Ok(slot)
    }

    fn push(&mut self, slot: usize, img: &Image, encoder: &Encoder) -> Result<(), Error> {
        #[cfg(feature = "experimental-images")]
        if self.tiled.is_some_and(|tile| {
            (img.width, img.height) != tile.size || encoder.format != tile.format
        }) {
            return Err(INVALID);
        }
        // Only the rightmost column and bottom row may be clipped.
        for (samples, extent, n) in [
            (img.width, self.size.0, self.columns),
            (img.height, self.size.1, self.rows),
        ] {
            if samples == 0 || (extent - 1) / samples != n - 1 {
                return Err(INVALID);
            }
        }
        if encoder.format == 8 {
            if self.collection.next_id() != 1
                || !self.encoded.is_empty()
                || self.settings.orientation != 1
            {
                return Err(crate::UNSUPPORTED);
            }
            let tile = crate::image::unci::convert(img)?;
            let file = tile.encode().map_err(Failure::from)?;
            if let Some(first) = self.raw.first() {
                let payloads = |data: &[u8]| {
                    properties(data, 1)
                        .into_iter()
                        .map(|p| (p.kind, p.payload.to_vec()))
                        .collect::<Vec<_>>()
                };
                if payloads(first) != payloads(&file) {
                    return Err(INVALID);
                }
            }
            let total = self.bytes.checked_add(file.len()).ok_or(Failure::Limit)?;
            if total > 256 << 20 {
                return Err(Failure::Limit.into());
            }
            self.bytes = total;
            self.ids[slot] = self.filled as u32 + 1 + u32::from(self.incremental);
            self.filled += 1;
            self.raw.push(file);
            return Ok(());
        }
        if !self.raw.is_empty() {
            return Err(INVALID);
        }
        let id =
            self.collection.next_id() + self.encoded.len() as u32 + u32::from(self.incremental);
        let s = &self.settings;
        let mut o = EncodingOptions {
            save_alpha: s.alpha,
            save_both: s.both,
            no_nclx: s.no_nclx,
            color_conversion_options: s.conversion,
            image_orientation: if self.orient_canvas { 1 } else { s.orientation },
            ..EncodingOptions::default()
        };
        let items = packets(id, img, encoder, &o, s.nclx)?;
        if id as usize + items.len() - usize::from(self.incremental) > 1000 {
            return Err(Failure::Limit.into());
        }
        let format = Format {
            size: (img.width, img.height),
            codec: encoder.format,
            chroma: encoder.chroma,
            pixi: pixels(&items[0].packet, 1)?,
            alpha: items
                .get(1)
                .map(|a| pixels(&a.packet, 1).map(|pixi| (img.premultiplied, pixi)))
                .transpose()?,
            color: s.nclx.or(img.profiles.nclx),
        };
        if self.format.as_ref().is_some_and(|f| f != &format) {
            return Err(INVALID);
        }
        let bytes = items
            .iter()
            .try_fold(self.bytes, |n, i| n.checked_add(i.packet.len()))
            .ok_or(Failure::Limit)?;
        if bytes > 256 << 20 {
            return Err(Failure::Limit.into());
        }
        if slot == 0 {
            let mut extras = items[0]
                .properties
                .iter()
                .filter(|(k, _)| !matches!(k, b"irot" | b"imir"))
                .cloned()
                .collect::<Properties>();
            if self.orient_canvas {
                o.image_orientation = s.orientation;
                extras.extend(orientation(&o)?);
            }
            self.extras = extras;
        }
        self.bytes = bytes;
        self.ids[slot] = id;
        self.filled += 1;
        self.format = Some(format);
        self.encoded.extend(items);
        Ok(())
    }

    pub(crate) fn rollback(&mut self, slot: usize) {
        let id = std::mem::take(&mut self.ids[slot]);
        if let Some(file) = self.raw.pop() {
            self.bytes -= file.len();
        }
        while self.encoded.last().is_some_and(|i| i.id >= id) {
            if let Some(item) = self.encoded.pop() {
                self.bytes -= item.packet.len();
            }
        }
        self.filled -= 1;
        if self.filled == 0 {
            self.format = None;
        }
    }

    pub(crate) fn finish(&self, ctx: &mut Context) -> Result<Handle, Error> {
        #[cfg(feature = "experimental-images")]
        if let Some(tile) = self.tiled {
            // The canvas is ID 1, drafts retain packets in arrival order.
            // Only the final offset table and packets are in row-major order.
            let packets = |base: u32| {
                self.ids
                    .iter()
                    .map(|id| {
                        self.encoded
                            .get(id.checked_sub(base).ok_or(INVALID)? as usize)
                            .map(|i| i.packet.as_slice())
                            .ok_or(INVALID)
                    })
                    .collect::<Result<Vec<_>, Error>>()
            };
            let files = packets(2)?;
            let masks;
            let alpha = if let Some((premultiplied, _)) =
                self.format.as_ref().and_then(|f| f.alpha.as_ref())
            {
                // Each alpha packet immediately follows the colour packet.
                masks = packets(1)?;
                Some((masks.as_slice(), *premultiplied))
            } else {
                None
            };
            let data = heif_core::mux_tiled_volume(
                &files,
                self.size,
                tile.fields,
                &tile.dimensions[..usize::from(tile.axes)],
                Some(&self.extras),
                alpha,
            )
            .map_err(Failure::from)?;
            return ctx.install_single(data);
        }
        let mut c = self.collection.clone();
        let id = c.next_id()
            + if self.incremental {
                0
            } else {
                (self.encoded.len() + self.raw.len()) as u32
            };
        c.items.extend_from_slice(&self.encoded);
        c.edits
            .grid(id, self.size, self.columns, self.rows, &self.ids)
            .map_err(Failure::from)?;
        if !self.raw.is_empty() {
            for (tile, file) in ((1 + u32::from(self.incremental))..).zip(&self.raw) {
                let index = ImageIndex::parse(file).map_err(Failure::from)?;
                let data = index.raw_item_data(1, 256 << 20).map_err(Failure::from)?;
                c.edits
                    .add_metadata(tile, *b"unci", &[], &[], data.into_owned())
                    .map_err(Failure::from)?;
                for p in index.associated_properties(1).map_err(Failure::from)? {
                    c.edits
                        .property(
                            tile,
                            tile,
                            p.kind,
                            p.payload.to_vec(),
                            !matches!(&p.kind, b"ispe" | b"colr"),
                        )
                        .map_err(Failure::from)?;
                }
            }
            return ctx.install_single(c.edits.write_uncompressed_grid(id).map_err(Failure::from)?);
        }
        let through = c.next_id() - 1;
        let pixi = &self.format.as_ref().ok_or(INVALID)?.pixi;
        c.edits
            .property(through, id, *b"pixi", pixi.clone(), true)
            .map_err(Failure::from)?;
        for (kind, body) in &self.extras {
            c.edits
                .property(
                    through,
                    id,
                    *kind,
                    body.clone(),
                    matches!(kind, b"imir" | b"irot"),
                )
                .map_err(Failure::from)?;
        }
        let primary = c.primary.load(Ordering::Relaxed);
        c.publish(ctx, if primary == 0 { id } else { primary }, id)
    }
}

#[repr(C)]
#[cfg(feature = "experimental-images")]
struct TiledParameters {
    version: i32,
    width: u32,
    height: u32,
    tile_width: u32,
    tile_height: u32,
    fourcc: u32,
    offset_bits: u8,
    size_bits: u8,
    dimensions: u8,
    extra: [u32; 8],
    sequential: u8,
}

#[cfg(feature = "experimental-images")]
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_add_tiled_image(
    ctx: Option<&mut Context>,
    params: Option<&TiledParameters>,
    options: *const EncodingOptions,
    encoder: Option<&Encoder>,
    mut out: Destination<'_>,
) -> Error {
    guarded(|| {
        if let Some(slot) = &mut out {
            slot.write(ptr::null_mut());
        }
        let (ctx, p, enc) = (ctx.ok_or(NULL)?, params.ok_or(NULL)?, encoder.ok_or(NULL)?);
        if p.version != 1
            || !matches!(enc.format, 1 | 4)
            || !ctx.bytes().is_empty()
            || ctx.early_items().is_some()
        {
            return Err(crate::UNSUPPORTED);
        }
        let fields = heif_core::TiledFields {
            offset_bits: p.offset_bits,
            size_bits: p.size_bits,
            sequential: p.sequential != 0,
        };
        fields.validate().map_err(|_| INVALID)?;
        if p.tile_width == 0 || p.tile_height == 0 {
            return Err(INVALID);
        }
        let (cols, rows) = (
            p.width.div_ceil(p.tile_width),
            p.height.div_ceil(p.tile_height),
        );
        let dimensions = p.extra.get(..usize::from(p.dimensions)).ok_or(INVALID)?;
        if dimensions.contains(&0) || cols == 0 || rows == 0 {
            return Err(INVALID);
        }
        let count =
            heif_core::TiledLayout::entry_count(cols, rows, dimensions).map_err(Failure::from)?;
        ctx.limits.check_tiles(count, 1)?;
        if count >= 1000 {
            return Err(Failure::Limit.into());
        }
        ctx.limits.check_pixels(p.tile_width, p.tile_height)?;
        // SAFETY: optional options are readable for the declared version.
        let settings = unsafe { Settings::copy(options) }?;
        let mut draft = GridDraft::new(ctx, (p.width, p.height), cols, rows, settings, true)?;
        draft.ids.resize(count as usize, 0);
        let mut shape = [0; 8];
        shape[..dimensions.len()].copy_from_slice(dimensions);
        draft.tiled = Some(TiledDraft {
            fields,
            axes: p.dimensions,
            dimensions: shape,
            size: (p.tile_width, p.tile_height),
            format: enc.format,
        });
        let mut info = Info::unfinished_grid(1, draft.size, true);
        info.tiled = true;
        deliver(out, ctx.begin_grid(draft, info)?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_encode_grid(
    ctx: Option<&mut Context>,
    tiles: *const *const Image,
    columns: u16,
    rows: u16,
    encoder: Option<&Encoder>,
    input: *const EncodingOptions,
    mut out: Destination<'_>,
) -> Error {
    guarded(|| {
        if let Some(v) = &mut out {
            v.write(ptr::null_mut());
        }
        let ctx = ctx.ok_or(NULL)?;
        let encoder = encoder.ok_or(NULL)?;
        if tiles.is_null() {
            return Err(NULL);
        }
        let (cols, rows) = (u32::from(columns), u32::from(rows));
        let n = count(cols, rows)?;
        // SAFETY: the ABI requires rows*columns live image pointers.
        let tiles = unsafe { std::slice::from_raw_parts(tiles, n) };
        let tiles = tiles
            .iter()
            .map(|p| {
                // SAFETY: each non-null tile lives through encoding. Repeats are allowed.
                unsafe { p.as_ref() }.ok_or(NULL)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let first = tiles[0];
        let last = tiles[n - 1];
        // No explicit canvas in this ABI. Only the last column and row
        // can shrink, and every tile on the same edge must agree.
        let clipped = (first.width, first.height) != (last.width, last.height);
        if clipped && !matches!(encoder.format, 1 | 4)
            || last.width > first.width
            || last.height > first.height
        {
            return Err(INVALID);
        }
        for (pos, tile) in (0u32..).zip(&tiles) {
            let width = if pos % cols == cols - 1 {
                last.width
            } else {
                first.width
            };
            let height = if pos / cols == rows - 1 {
                last.height
            } else {
                first.height
            };
            if width == 0 || height == 0 || (tile.width, tile.height) != (width, height) {
                return Err(INVALID);
            }
            ctx.limits.check_pixels(width, height)?;
        }
        let extent = |full: u32, count: u32, edge: u32| {
            full.checked_mul(count - 1)
                .and_then(|n| n.checked_add(edge))
                .ok_or(Failure::Limit)
        };
        let size = (
            extent(first.width, cols, last.width)?,
            extent(first.height, rows, last.height)?,
        );
        // SAFETY: the optional versioned options remain live during this call.
        let mut settings = unsafe { Settings::copy(input) }?;
        if !input.is_null() && settings.nclx.is_none() {
            settings.nclx = first.profiles.nclx;
        }
        let mut grid = GridDraft::new(ctx, size, cols, rows, settings, false)?;
        // Preserve upstream per-tile orientation for uniform input.
        // Visible edges must be clipped before orienting the assembled image.
        grid.orient_canvas = clipped;
        for (pos, image) in (0u32..).zip(tiles) {
            grid.push_visible(pos % cols, pos / cols, image, encoder, &ctx.limits, None)?;
        }
        deliver(out, grid.finish(ctx)?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_add_grid_image(
    ctx: Option<&mut Context>,
    width: u32,
    height: u32,
    columns: u32,
    rows: u32,
    input: *const EncodingOptions,
    mut out: Destination<'_>,
) -> Error {
    guarded(|| {
        if let Some(v) = &mut out {
            v.write(ptr::null_mut());
        }
        let ctx = ctx.ok_or(NULL)?;
        // SAFETY: the optional versioned options remain live during this call.
        let settings = unsafe { Settings::copy(input) }?;
        let grid = GridDraft::new(ctx, (width, height), columns, rows, settings, true)?;
        let info = Info::unfinished_grid(
            grid.collection.next_id(),
            grid.size,
            grid.collection.items.is_empty(),
        );
        deliver(out, ctx.begin_grid(grid, info)?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
extern "C" fn heif_context_add_image_tile(
    ctx: Option<&mut Context>,
    handle: Option<&Handle>,
    x: u32,
    y: u32,
    image: Option<&Image>,
    encoder: Option<&Encoder>,
) -> Error {
    guarded(|| {
        let ctx = ctx.ok_or(NULL)?;
        let (handle, img, enc) = (
            handle.ok_or(NULL)?,
            image.ok_or(NULL)?,
            encoder.ok_or(NULL)?,
        );
        ctx.limits.check_pixels(img.width, img.height)?;
        if handle.info.unci {
            if enc.format != 8 || !std::ptr::eq(handle.settings(), ctx.settings.as_ref()) {
                return Err(super::INVALID);
            }
            return crate::image::unci::tile(ctx, x, y, img);
        }
        add_tile(ctx, handle, x, y, img, enc, None)
    })
}

fn add_tile(
    ctx: &mut Context,
    handle: &Handle,
    x: u32,
    y: u32,
    img: &Image,
    enc: &Encoder,
    axes: Option<&[u32]>,
) -> Result<(), Error> {
    let limits = Arc::clone(&ctx.limits);
    let grid = ctx.draft(handle)?;
    let slot = grid.push_visible(x, y, img, enc, &limits, axes)?;
    if grid.filled == grid.ids.len() {
        ctx.complete_grid(slot)?;
    }
    Ok(())
}

// The upstream two-coordinate call above continues to address the first
// slice. The experimental extension passes all coordinates per call, so
// different callers never share a mutable current-slice selection.
#[cfg(feature = "experimental-images")]
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_rs_context_add_image_tile_at(
    ctx: Option<&mut Context>,
    handle: Option<&Handle>,
    x: u32,
    y: u32,
    coordinates: *const u32,
    count: usize,
    image: Option<&Image>,
    encoder: Option<&Encoder>,
) -> Error {
    guarded(|| {
        let ctx = ctx.ok_or(NULL)?;
        let h = handle.ok_or(NULL)?;
        let img = image.ok_or(NULL)?;
        if !h.info.tiled || count > 8 {
            return Err(INVALID);
        }
        // SAFETY: The caller supplies count initialized coordinate words.
        let axes = unsafe { crate::ffi::array(coordinates, count) }?;
        ctx.limits.check_pixels(img.width, img.height)?;
        add_tile(ctx, h, x, y, img, encoder.ok_or(NULL)?, Some(&axes))
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_add_overlay_image(
    ctx: Option<&mut Context>,
    width: u32,
    height: u32,
    n: u16,
    ids: *const u32,
    offsets: *const i32,
    background: *const u16,
    mut out: Destination<'_>,
) -> Error {
    guarded(|| {
        if let Some(v) = &mut out {
            v.write(ptr::null_mut());
        }
        let ctx = ctx.ok_or(NULL)?;
        if ids.is_null() {
            return Err(NULL);
        }
        if n == 0 || n as usize > MAX_OVERLAY_LAYERS || width == 0 || height == 0 {
            return Err(INVALID);
        }
        ctx.limits.check_pixels(width, height)?;
        // SAFETY: ids has n entries, offsets has two per layer when present.
        let ids = unsafe { std::slice::from_raw_parts(ids, n as usize) };
        // SAFETY: optional array of n signed coordinate pairs.
        let positions = (!offsets.is_null())
            .then(|| unsafe { std::slice::from_raw_parts(offsets.cast::<[i32; 2]>(), n as usize) });
        // SAFETY: optional array of four 16-bit components.
        let rgba = unsafe { background.cast::<[u16; 4]>().as_ref() }
            .copied()
            .unwrap_or_default();
        let mut c = ctx.collection()?;
        let index = ImageIndex::parse(ctx.bytes()).map_err(Failure::from)?;
        let mut layers = Vec::with_capacity(ids.len());
        for (pos, &id) in ids.iter().enumerate() {
            if !index
                .item(id)
                .is_some_and(|i| i.is_image && !i.is_auxiliary && !i.is_thumbnail)
            {
                return Err(INVALID);
            }
            let [x, y] = positions.map_or([0, 0], |v| v[pos]);
            layers.push(OverlayLayer { id, x, y });
        }
        let id = c.next_id();
        c.edits
            .overlay(id, (width, height), rgba, &layers)
            .map_err(Failure::from)?;
        c.edits
            .property(id, id, *b"pixi", pixels(ctx.bytes(), ids[0])?, true)
            .map_err(Failure::from)?;
        let primary = c.primary.load(Ordering::Relaxed);
        // A hidden input cannot remain a valid pitm. An independent primary
        // stays selected until the client explicitly selects the new overlay.
        let handle = c.publish(ctx, if ids.contains(&primary) { id } else { primary }, id)?;
        deliver(out, handle);
        Ok(())
    })
}
