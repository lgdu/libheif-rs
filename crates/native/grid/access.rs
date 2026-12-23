// SPDX-License-Identifier: LGPL-3.0-or-later
//! Random access to a primary grid. Retain item metadata across requests.
use super::{
    Band, Canvas, Invalid, Limit, MAX_PIXELS, Result, Target, Transform, Unsupported, canvas_bytes,
    check_depths, grid_format, render_grid, tile_format,
};
use crate::{
    AlphaPrecision, DecodeError::Container, Image, RgbaImage, WideFormat, WideImage, alpha_grid,
};
use heif_core::{Grid, ImageIndex, PrimaryItem};
use heif_pixels::Output;
use std::sync::Mutex;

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
    /// libheif 1.23.7 reports the visible width of a partial first column,
    /// or zero when the column is complete. The actual left crop is the
    /// complement of a nonzero value within the tile.
    pub left_offset: u32,
    /// As for [`Self::left_offset`], along the vertical axis.
    pub top_offset: u32,
}

impl GridTiling {
    fn from_grid(grid: &Grid<'_>, t: Transform) -> Result<Self> {
        let first = grid.tiles.first().ok_or(Invalid("empty grid"))?;
        let check = |w: u32, h: u32| {
            if t.transpose { (h, w) } else { (w, h) }
        };
        let (columns, rows) = check(grid.columns, grid.rows);
        let (tile_width, tile_height) = check(first.width, first.height);
        let (image_width, image_height) = check(grid.width, grid.height);
        if tile_width == 0
            || tile_height == 0
            || tile_width.checked_mul(tile_height).ok_or(Limit)? > MAX_PIXELS
        {
            return Err(Limit);
        }
        Ok(Self {
            columns,
            rows,
            tile_width,
            tile_height,
            image_width,
            image_height,
            left_offset: if t.flip_x {
                image_width % tile_width
            } else {
                0
            },
            top_offset: if t.flip_y {
                image_height % tile_height
            } else {
                0
            },
        })
    }

    fn contains(self, x: u32, y: u32) -> bool {
        x < self.columns && y < self.rows
    }

    /// (x, y, width, height) of the visible tile in the image. Adjacent
    /// rectangles meet without gaps, even for rotated partial edge tiles.
    pub fn visible_rect(self, x: u32, y: u32) -> Option<(u32, u32, u32, u32)> {
        if !self.contains(x, y) {
            return None;
        }
        let axis = |i: u32, span: u32, first: u32, size: u32| {
            let first = if first == 0 { span } else { first };
            if first > span || first == 0 {
                return None;
            }
            if i == 0 {
                return Some((0, first.min(size)));
            }
            let start = (i - 1).checked_mul(span)?.checked_add(first)?;
            (start < size).then(|| (start, span.min(size - start)))
        };
        let (x, w) = axis(x, self.tile_width, self.left_offset, self.image_width)?;
        let (y, h) = axis(y, self.tile_height, self.top_offset, self.image_height)?;
        Some((x, y, w, h))
    }

    /// (x, y, width, height) to keep **inside** the returned full tile.
    /// The visible decode methods apply this crop during conversion.
    pub fn visible_crop(self, x: u32, y: u32) -> Option<(u32, u32, u32, u32)> {
        let (_, _, w, h) = self.visible_rect(x, y)?;
        let left = if x == 0 && self.left_offset != 0 {
            self.tile_width - w
        } else {
            0
        };
        let top = if y == 0 && self.top_offset != 0 {
            self.tile_height - h
        } else {
            0
        };
        Some((left, top, w, h))
    }
}

struct Plane<'a> {
    grid: Grid<'a>,
    transform: Transform,
    tiling: GridTiling,
}

impl<'a> Plane<'a> {
    fn new(grid: Grid<'a>) -> Result<Self> {
        if grid.clean_aperture.is_some() || grid.tiles.iter().any(|t| t.has_transform) {
            return Err(Unsupported("grid aperture or transformed tile"));
        }
        let transform = Transform::new(&grid.orientation);
        let tiling = GridTiling::from_grid(&grid, transform)?;
        Ok(Self {
            grid,
            transform,
            tiling,
        })
    }

    fn item(&self, x: u32, y: u32) -> Result<&PrimaryItem<'a>> {
        if !self.tiling.contains(x, y) {
            return Err(Invalid("grid tile index"));
        }
        let x = if self.transform.flip_x {
            self.tiling.columns - 1 - x
        } else {
            x
        };
        let y = if self.transform.flip_y {
            self.tiling.rows - 1 - y
        } else {
            y
        };
        let (column, row) = if self.transform.transpose {
            (y, x)
        } else {
            (x, y)
        };
        self.grid
            .tile(column, row)
            .ok_or(Invalid("grid tile index"))
    }

    fn render(&self, at: Request, target: Target<'_>) -> Result<Output> {
        if at.whole {
            return render_grid(&self.grid, 1, None, target);
        }
        let item = self.item(at.x, at.y)?;
        // In particular, HEVC validation walks the coded NAL units. Only
        // inspect the requested tile, so a bad neighbour remains isolated.
        let format = tile_format(item)?;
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
            grid.orientation.clear();
            grid.clean_aperture = None;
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
            // A cropped coded mask has no coverage outside its clean
            // aperture, even if its coded size matches the padded tile.
            mask.tiling != color.tiling
                || mask.grid.tiles[0].clean_aperture.is_some()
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
                tile_width: t.image_width,
                tile_height: t.image_height,
                top_offset: 0,
                left_offset: 0,
                ..t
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
                alpha.render(at, Target::Alpha)
            })
            .transpose()
    }

    /// Decode the entire opaque 8-bit grid in libheif 1.23.7's conversion
    /// order. For certain transforms of subsampled images, including a
    /// mirror on an odd 4:2:0 canvas, libheif bilinearly upsamples chroma
    /// across tile boundaries before transforming the assembled image.
    /// This can require extra full-size buffers and differ from stitching
    /// independent tiles, even when every full tile matches libheif.
    pub fn decode_rgb_like_libheif(&self) -> Result<Image> {
        if self.has_alpha() {
            return Err(Unsupported("auxiliary alpha image"));
        }
        super::chroma::display(&self.color.grid)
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

    /// Decode an 8-bit base to RGBA8, retaining edge padding and association.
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
        if tile_format(self.color.item(at.x, at.y)?)?.bit_depth() != 8 {
            return Err(Unsupported("RGBA8 source depth"));
        }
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
