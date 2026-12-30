// SPDX-License-Identifier: LGPL-3.0-or-later
//! Random access to a primary grid. Retain item metadata across requests.
use super::{
    Band, Canvas, Invalid, Limit, MAX_PIXELS, Result, Target, Transform, Unsupported, canvas_bytes,
    check_depths, grid_format, planar, render_grid, tile_format,
};
use crate::{
    AlphaPrecision, DecodeError::Container, Image, RgbaImage, WideFormat, WideImage, alpha_grid,
};
use heif_core::{Grid, ImageIndex, PrimaryItem};
use heif_pixels::Output;
use std::sync::Mutex;

mod neighbors;

/// Tile and image sizes in the coordinate system selected when opening a
/// [`GridDecoder`]. Indices start at (0, 0) in the top left. For placement
/// use [`Self::visible_rect`] and [`Self::visible_crop`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct GridTiling {
    pub columns: u32,
    pub rows: u32,
    pub tile_width: u32,
    pub tile_height: u32,
    pub image_width: u32,
    pub image_height: u32,
    /// libheif 1.23.7 reports the visible remainder of a partial first
    /// column, plus any aperture offsets. Use [Self::visible_crop] for
    /// pixel coordinates, including when a crop hides complete tiles.
    pub left_offset: u32,
    /// As for [`Self::left_offset`], along the vertical axis.
    pub top_offset: u32,
    // Visible window in the padded, display-oriented tile lattice. Kept
    // separate from libheif's reported offsets, which can exceed one tile.
    visible: (u32, u32, u32, u32),
}

impl GridTiling {
    fn from_grid(grid: &Grid<'_>, t: Transform) -> Result<Self> {
        Self::from_parts(
            (grid.width, grid.height),
            (grid.columns, grid.rows),
            grid.tile_dimensions().map_err(Container)?,
            &grid.orientation,
            grid.clean_aperture,
            grid.crop_index,
            t,
        )
    }

    pub(super) fn from_parts(
        (width, height): (u32, u32),
        (columns, rows): (u32, u32),
        (tw, th): (u32, u32),
        orientation: &[heif_core::Orientation],
        clean_aperture: Option<&[u8]>,
        crop_index: usize,
        t: Transform,
    ) -> Result<Self> {
        if tw == 0 || th == 0 {
            return Err(Invalid("empty tile"));
        }
        if tw.checked_mul(th).ok_or(Limit)? > MAX_PIXELS {
            return Err(Limit);
        }
        let axes = |x, y| if t.transpose { (y, x) } else { (x, y) };
        let (columns, rows) = axes(columns, rows);
        let (tile_width, tile_height) = axes(tw, th);
        let (image_width, image_height) = axes(width, height);

        // Track true padding and libheif 1.23.7's public tiling fields in
        // parallel. The latter use remainders and inclusive crop endpoints,
        // while pixel placement requires distances to the four outer edges.
        let mut offsets = [0, 0, width % tw, height % th];
        let mut margins = [0, 0, (tw - offsets[2]) % tw, (th - offsets[3]) % th];
        let (mut w, mut h) = (width, height);
        let mut visible = (w, h);
        for pos in 0..=orientation.len() {
            if let Some(clap) = clean_aperture.filter(|_| pos == crop_index) {
                let (x, y, cw, ch) = heif_core::grid_crop(w, h, clap).map_err(Container)?;
                visible = (cw, ch);
                for (slot, extra) in offsets.iter_mut().zip([x, y, x + cw - 1, y + ch - 1]) {
                    *slot = slot.checked_add(extra).ok_or(Limit)?;
                }
                for (slot, extra) in margins.iter_mut().zip([x, y, w - x - cw, h - y - ch]) {
                    *slot = slot.checked_add(extra).ok_or(Limit)?;
                }
            }
            let Some(op) = orientation.get(pos) else {
                break;
            };
            use heif_core::Orientation::{Mirror, Rotate};
            if matches!(op, Rotate(1 | 3)) {
                (w, h) = (h, w);
                visible = (visible.1, visible.0);
            }
            for sides in [&mut margins, &mut offsets] {
                match *op {
                    Rotate(turn) => sides.rotate_left(usize::from(turn) % 4),
                    Mirror(0) => sides.swap(1, 3),
                    Mirror(_) => sides.swap(0, 2),
                }
            }
        }
        Ok(Self {
            columns,
            rows,
            tile_width,
            tile_height,
            image_width,
            image_height,
            left_offset: offsets[0],
            top_offset: offsets[1],
            visible: (margins[0], margins[1], visible.0, visible.1),
        })
    }

    /// Size after all parent transforms. As in libheif's tiling query,
    /// `image_width` and `image_height` exclude the effect of a parent clap.
    pub fn visible_size(self) -> (u32, u32) {
        (self.visible.2, self.visible.3)
    }

    pub(super) fn stored_index(self, x: u32, y: u32, t: Transform) -> Result<usize> {
        if !self.contains(x, y) {
            return Err(Invalid("grid tile index"));
        }
        let x = if t.flip_x { self.columns - 1 - x } else { x };
        let y = if t.flip_y { self.rows - 1 - y } else { y };
        let (column, row) = if t.transpose { (y, x) } else { (x, y) };
        let columns = if t.transpose { self.rows } else { self.columns };
        Ok((row * columns + column) as usize)
    }

    pub(super) fn clip_planar(
        self,
        image: crate::PlanarImage,
        x: u32,
        y: u32,
    ) -> Result<crate::PlanarImage> {
        let (x, y, w, h) = self
            .visible_crop(x, y)
            .ok_or(Invalid("tile outside aperture"))?;
        if (image.width, image.height) != (self.tile_width, self.tile_height) {
            return Err(Invalid("tile dimensions"));
        }
        if (image.width, image.height) == (w, h) {
            return Ok(image);
        }
        let clipped = image.crop(x, image.width - x - w, y, image.height - y - h)?;
        if clipped.format != image.format && !clipped.source_color.full_range {
            return super::chroma::full_range(clipped);
        }
        Ok(clipped)
    }

    fn contains(self, x: u32, y: u32) -> bool {
        x < self.columns && y < self.rows
    }

    fn intersect(self, x: u32, y: u32, local: bool) -> Option<(u32, u32, u32, u32)> {
        if !self.contains(x, y) {
            return None;
        }
        let axis = |index: u32, span: u32, origin: u32, size: u32| {
            let start = index.checked_mul(span)?;
            let lo = start.max(origin);
            let hi = start.checked_add(span)?.min(origin.checked_add(size)?);
            (lo < hi).then(|| (lo - if local { start } else { origin }, hi - lo))
        };
        let (l, t, w, h) = self.visible;
        let (x, width) = axis(x, self.tile_width, l, w)?;
        let (y, height) = axis(y, self.tile_height, t, h)?;
        Some((x, y, width, height))
    }

    /// (x, y, width, height) in the visible canvas. Returns None for
    /// out-of-range indices or a tile fully outside the clean aperture.
    pub fn visible_rect(self, x: u32, y: u32) -> Option<(u32, u32, u32, u32)> {
        self.intersect(x, y, false)
    }

    /// (x, y, width, height) inside the full tile, or None when invisible.
    pub fn visible_crop(self, x: u32, y: u32) -> Option<(u32, u32, u32, u32)> {
        self.intersect(x, y, true)
    }
}

// Crop after converting a full tile so an odd clip origin cannot change
// the colour of the retained pixels. Row destinations never follow sources.
fn crop_packed(mut output: Output, (x, y, w, h): (u32, u32, u32, u32)) -> Result<Output> {
    let (width, height) = (output.width, output.height);
    if x + w > width || y + h > height || width == 0 || height == 0 {
        return Err(Invalid("tile crop"));
    }
    let bpp = output.bytes.len() / (width as usize * height as usize);
    let pitch = w as usize * bpp;
    for row in 0..h as usize {
        let start = ((row + y as usize) * width as usize + x as usize) * bpp;
        output.bytes.copy_within(start..start + pitch, row * pitch);
    }
    output.width = w;
    output.height = h;
    output.bytes.truncate(h as usize * pitch);
    Ok(output)
}

struct Plane<'a> {
    grid: Grid<'a>,
    transform: Transform,
    tiling: GridTiling,
}

impl<'a> Plane<'a> {
    fn new(grid: Grid<'a>) -> Result<Self> {
        let transform = Transform::new(&grid.orientation);
        let tiling = GridTiling::from_grid(&grid, transform)?;
        Ok(Self {
            grid,
            transform,
            tiling,
        })
    }

    fn index(&self, x: u32, y: u32) -> Result<usize> {
        self.tiling.stored_index(x, y, self.transform)
    }

    fn item(&self, x: u32, y: u32) -> Result<&PrimaryItem<'_>> {
        self.grid
            .tiles
            .get(self.index(x, y)?)
            .ok_or(Invalid("grid tile index"))
    }

    fn planar(&self, at: Request) -> Result<crate::PlanarImage> {
        if at.whole {
            return planar::assemble(&self.grid, 1, None);
        }
        let i = self.index(at.x, at.y)?;
        check_depths(&self.grid, tile_format(&self.grid.tiles[i])?)?;
        let image = planar::tile(&self.grid, i)?;
        if !at.clip {
            return Ok(image);
        }
        self.tiling.clip_planar(image, at.x, at.y)
    }

    fn render(&self, at: Request, target: Target<'_>) -> Result<Output> {
        if at.whole {
            return render_grid(&self.grid, 1, None, target);
        }
        let item = self.item(at.x, at.y)?;
        // Inspect only the selected tile, isolating bad neighbouring packets.
        let format = tile_format(item)?;
        if item.has_transform
            || self.grid.clean_aperture.is_some()
            || super::chroma::needs_full_chroma(
                item.width,
                item.height,
                format,
                &self.grid.orientation,
            )
        {
            let full = self.planar(Request { clip: false, ..at })?;
            let output = planar::render(full, target)?;
            if !at.clip {
                return Ok(output);
            }
            let crop = self
                .tiling
                .visible_crop(at.x, at.y)
                .ok_or(Invalid("tile outside aperture"))?;
            return crop_packed(output, crop);
        }
        check_depths(&self.grid, format)?;
        let bpp = match target {
            Target::Rgb => 3,
            Target::Alpha => format.bytes_per_sample(),
            Target::Wide(f) | Target::WideAlpha(f) => f.bytes_per_pixel(),
            _ => unreachable!(),
        };
        let (width, height) = if at.clip {
            let (_, _, w, h) = self
                .tiling
                .visible_rect(at.x, at.y)
                .ok_or(Invalid("grid tile index"))?;
            (w, h)
        } else {
            (self.tiling.tile_width, self.tiling.tile_height)
        };
        let stride = width as usize * bpp;
        let mut bytes = canvas_bytes(target, stride * height as usize, false)?;
        let (w, h) = self.transform.axes(width as usize, height as usize);
        // Use the same clipped strip conversion and orientation as the full
        // compositor, with exactly one tile at local destination (0, 0).
        let color = Canvas {
            codec_threads: 1,
            striped: false,
            target,
            layout: self.transform,
            stride,
            bands: vec![Band {
                top: 0,
                bytes: Mutex::new(&mut bytes),
            }],
            color: self.grid.color,
            strict: None,
            width: w,
            height: h,
        }
        .tile(item, 0, 0, None)?;
        Ok(Output {
            width,
            height,
            bytes,
            color,
            format,
        })
    }
}

#[derive(Clone, Copy)]
struct Request {
    x: u32,
    y: u32,
    clip: bool,
    whole: bool,
}

/// An indexed single-level primary grid. Construction resolves the container
/// and the coded extents once. Each request decodes just the selected colour
/// tile and its matching alpha tile, without creating a full image canvas.
///
/// A differently tiled mask exposes one decodable tile covering the entire
/// image, following libheif. [`Self::color_tiling`] and [`Self::tile_id`] still
/// describe the underlying colour grid. RGB-only requests reject stored alpha.
pub struct GridDecoder<'a> {
    color: Plane<'a>,
    alpha: Option<Plane<'a>>,
    premultiplied: bool,
    shared_alpha: bool,
    whole: bool,
}

impl<'a> GridDecoder<'a> {
    /// When `process_transformations` is true, indices and pixels are in
    /// display order after the grid's rotations and mirrors. Otherwise
    /// they are in stored order. This API does not follow nested grids.
    pub fn new(data: &'a [u8], process_transformations: bool) -> Result<Self> {
        crate::check_brand(data)?;
        let index = ImageIndex::parse(data).map_err(Container)?;
        let mut grid = index.grid().map_err(Container)?;
        let kind = if cfg!(heif_av1) { b"av01" } else { b"hvc1" };
        if grid.tiles.iter().any(|tile| &tile.kind != kind) {
            return Err(Unsupported("grid tile codec"));
        }
        if !process_transformations {
            grid.ignore_transformations().map_err(Container)?;
        }
        let mut shared_alpha = false;
        let alpha = if grid.has_alpha {
            let (mask, shared) = alpha_grid::resolve(&index, &grid, process_transformations)?;
            shared_alpha = shared;
            grid.has_alpha = false;
            Some(Plane::new(mask)?)
        } else {
            None
        };
        let color = Plane::new(grid)?;
        let whole = alpha.as_ref().is_some_and(|mask| {
            // Only a standalone coded mask can have its aperture moved
            // onto the decoder view. Matching grid children are already
            // measured after their own crops and remain seekable.
            mask.tiling != color.tiling
                || (mask.grid.tiles[0].id == mask.grid.id
                    && mask.grid.tiles[0].clean_aperture.is_some())
                || (mask.grid.columns, mask.grid.rows) != (color.grid.columns, color.grid.rows)
        });
        let decoder = Self {
            color,
            alpha,
            premultiplied: alpha_grid::premultiplied(&index),
            shared_alpha,
            whole,
        };
        if whole {
            let t = decoder.tiling();
            if t.tile_width.checked_mul(t.tile_height).ok_or(Limit)? > MAX_PIXELS {
                return Err(Limit);
            }
        }
        Ok(decoder)
    }

    /// The layout of independently decodable tiles, including alpha.
    pub fn tiling(&self) -> GridTiling {
        let t = self.color_tiling();
        if self.whole {
            GridTiling {
                rows: 1,
                columns: 1,
                tile_width: t.visible.2,
                tile_height: t.visible.3,
                image_width: t.visible.2,
                image_height: t.visible.3,
                visible: (0, 0, t.visible.2, t.visible.3),
                top_offset: 0,
                left_offset: 0,
            }
        } else {
            t
        }
    }

    /// The colour grid before a differently tiled mask forces whole-image decoding.
    pub fn color_tiling(&self) -> GridTiling {
        self.color.tiling
    }

    /// Look up a colour item without decoding. Uses [`Self::color_tiling`].
    pub fn tile_id(&self, x: u32, y: u32) -> Result<u32> {
        Ok(self.color.item(x, y)?.id)
    }

    /// True if an alpha plane must be preserved.
    pub fn has_alpha(&self) -> bool {
        self.alpha.is_some()
    }

    /// Whether the stored colour samples are premultiplied.
    pub fn is_premultiplied(&self) -> bool {
        self.premultiplied
    }

    fn request(&self, x: u32, y: u32, clip: bool) -> Result<Request> {
        if !self.tiling().contains(x, y) {
            return Err(Invalid("grid tile index"));
        }
        if clip && self.tiling().visible_rect(x, y).is_none() {
            return Err(Invalid("tile outside aperture"));
        }
        Ok(Request {
            x,
            y,
            clip,
            whole: self.whole,
        })
    }

    fn mask(&self, at: Request) -> Result<Option<Output>> {
        self.alpha
            .as_ref()
            .map(|alpha| {
                let format = if at.whole {
                    grid_format(&alpha.grid)?
                } else {
                    tile_format(alpha.item(at.x, at.y)?)?
                };
                if !self.shared_alpha && format.plane_count() != 1 {
                    return Err(Unsupported("alpha sampling"));
                }
                let plane = alpha.render(at, Target::Alpha)?;
                if at.whole {
                    alpha_grid::fit(plane, self.color.tiling.visible_size())
                } else {
                    Ok(plane)
                }
            })
            .transpose()
    }

    /// Apply the parent's transformations after assembling the native
    /// samples. This lets a bilinear chroma filter span tile boundaries.
    /// RGB8 conversion follows libheif even for 10/12-bit inputs.
    pub fn decode_rgb_like_libheif(&self) -> Result<Image> {
        let grid = &self.color.grid;
        // Keep the direct strip renderer for grids where conversion and
        // orientation commute. Avoid allocating a second camera-sized image.
        if grid.clean_aperture.is_none()
            && !self.has_alpha()
            && !grid.tiles.iter().any(|t| t.has_transform)
        {
            let format = grid_format(grid)?;
            if !super::chroma::needs_full_chroma(grid.width, grid.height, format, &grid.orientation)
            {
                return Ok(render_grid(grid, 1, None, Target::Rgb)?.into_rgb());
            }
        }
        let image = self.decode_planar()?;
        Ok(planar::render(image, Target::Rgb)?.into_rgb())
    }

    /// Whole-image conversion with cross-tile interpolation, retaining
    /// 10/12-bit precision. The input must be opaque.
    pub fn decode_wide_like_libheif(&self, format: WideFormat) -> Result<WideImage> {
        let image = self.decode_planar()?;
        alpha_grid::pack_wide(
            planar::render(image, Target::Wide(format))?,
            None,
            format,
            AlphaPrecision::Libheif,
        )
    }

    /// Whole opaque image. A crop or orientation that changes the chroma
    /// phase can promote subsampled planes to 4:4:4, preserving bit depth.
    pub fn decode_planar(&self) -> Result<crate::PlanarImage> {
        if self.has_alpha() {
            return Err(Unsupported("auxiliary alpha image"));
        }
        planar::assemble(&self.color.grid, 1, None)
    }

    /// Return one opaque tile with all its native samples, including padding.
    pub fn decode_tile_planar(&self, x: u32, y: u32) -> Result<crate::PlanarImage> {
        if self.has_alpha() {
            return Err(Unsupported("auxiliary alpha image"));
        }
        self.color.planar(self.request(x, y, false)?)
    }

    /// Return the visible part of one opaque tile. Interpolation is local
    /// to this tile. Use [Self::decode_planar] for cross-tile filtering.
    pub fn decode_visible_tile_planar(&self, x: u32, y: u32) -> Result<crate::PlanarImage> {
        if self.has_alpha() {
            return Err(Unsupported("auxiliary alpha image"));
        }
        self.color.planar(self.request(x, y, true)?)
    }

    /// Return native colour and coverage for one full transparent tile.
    pub fn decode_tile_planar_with_alpha(&self, x: u32, y: u32) -> Result<crate::AlphaImage> {
        self.planar_alpha(self.request(x, y, false)?)
    }

    /// Return the visible part of one transparent tile at both original depths.
    pub fn decode_visible_tile_planar_with_alpha(
        &self,
        x: u32,
        y: u32,
    ) -> Result<crate::AlphaImage> {
        self.planar_alpha(self.request(x, y, true)?)
    }

    fn planar_alpha(&self, at: Request) -> Result<crate::AlphaImage> {
        let mask = self.mask(at)?.ok_or(Unsupported("missing alpha image"))?;
        alpha_grid::pack_planar(self.color.planar(at)?, mask, self.premultiplied)
    }

    /// Decode an opaque tile to RGB8, retaining any edge padding.
    pub fn decode_tile(&self, x: u32, y: u32) -> Result<Image> {
        self.rgb(self.request(x, y, false)?)
    }

    /// As [`Self::decode_tile`], with edge padding removed.
    pub fn decode_visible_tile(&self, x: u32, y: u32) -> Result<Image> {
        self.rgb(self.request(x, y, true)?)
    }

    fn rgb(&self, at: Request) -> Result<Image> {
        if self.has_alpha() {
            return Err(Unsupported("auxiliary alpha image"));
        }
        Ok(self.color.render(at, Target::Rgb)?.into_rgb())
    }

    /// Decode a tile to RGBA8, retaining edge padding and association.
    /// The source depth and alpha rules are the same as for [`crate::decode_rgba`].
    pub fn decode_tile_rgba(&self, x: u32, y: u32) -> Result<RgbaImage> {
        self.decode_tile_rgba_with_precision(x, y, AlphaPrecision::default())
    }

    /// As [`Self::decode_tile_rgba`], with edge padding removed.
    pub fn decode_visible_tile_rgba(&self, x: u32, y: u32) -> Result<RgbaImage> {
        self.decode_visible_tile_rgba_with_precision(x, y, AlphaPrecision::default())
    }

    /// Select alpha quantization for a complete RGBA8 tile.
    pub fn decode_tile_rgba_with_precision(
        &self,
        x: u32,
        y: u32,
        precision: AlphaPrecision,
    ) -> Result<RgbaImage> {
        self.rgba(self.request(x, y, false)?, precision)
    }

    /// Select alpha quantization for a clipped RGBA8 tile.
    pub fn decode_visible_tile_rgba_with_precision(
        &self,
        x: u32,
        y: u32,
        precision: AlphaPrecision,
    ) -> Result<RgbaImage> {
        self.rgba(self.request(x, y, true)?, precision)
    }

    fn rgba(&self, at: Request, precision: AlphaPrecision) -> Result<RgbaImage> {
        crate::rgba::check_rgba8_depth(
            tile_format(self.color.item(at.x, at.y)?)?.bit_depth(),
            self.has_alpha(),
        )?;
        let rgb = self.color.render(at, Target::Rgb)?;
        alpha_grid::pack_rgba8(rgb, self.mask(at)?, precision, self.premultiplied)
    }

    /// Decode a complete wide RGB(A) tile, retaining 10/12-bit source
    /// precision and returning the association flag alongside the pixels.
    pub fn decode_tile_wide(
        &self,
        x: u32,
        y: u32,
        format: WideFormat,
        precision: AlphaPrecision,
    ) -> Result<(WideImage, bool)> {
        self.wide(self.request(x, y, false)?, format, precision)
    }

    /// As [`Self::decode_tile_wide`], with edge padding removed.
    pub fn decode_visible_tile_wide(
        &self,
        x: u32,
        y: u32,
        format: WideFormat,
        precision: AlphaPrecision,
    ) -> Result<(WideImage, bool)> {
        self.wide(self.request(x, y, true)?, format, precision)
    }

    fn wide(
        &self,
        at: Request,
        format: WideFormat,
        precision: AlphaPrecision,
    ) -> Result<(WideImage, bool)> {
        let target = if self.has_alpha() {
            if !matches!(format, WideFormat::RgbaLe | WideFormat::RgbaBe) {
                return Err(Unsupported("auxiliary alpha image"));
            }
            Target::WideAlpha(format)
        } else {
            Target::Wide(format)
        };
        let output = self.color.render(at, target)?;
        let image = alpha_grid::pack_wide(output, self.mask(at)?, format, precision)?;
        Ok((image, self.premultiplied))
    }
}

#[cfg(all(test, feature = "encode"))]
mod tests;
