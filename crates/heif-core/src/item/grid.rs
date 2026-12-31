// SPDX-License-Identifier: LGPL-3.0-or-later
//! Resolve a grid without decoding its pictures or allocating a canvas.
use super::{
    Error, ImageIndex, MAX_ITEM_BYTES, MAX_ITEMS, Nclx, PrimaryItem, Reader, Result, item_type,
    metadata, required, visit_associations, visit_locations,
};
use crate::BoxView;

mod aperture;
mod preflight;
pub use aperture::grid_crop;
pub(super) use aperture::{camera_crop, region_crop};

/// An independently coded image or a one-level grid of coded tiles.
/// For nested grids and identity images use [`crate::DerivedImage`].
#[derive(Debug)]
pub enum PrimaryImage<'a> {
    Coded(PrimaryItem<'a>),
    Grid(Grid<'a>),
}

impl<'a> PrimaryImage<'a> {
    /// Resolve the primary image. Independent items keep the fast path of
    /// [`PrimaryItem::parse`] without allocating a collection index.
    pub fn parse(file: &'a [u8]) -> Result<Self> {
        let (meta, id) = metadata(file)?;
        let kind = item_type(required(meta, b"iinf")?, id)?;
        if &kind == b"grid" {
            Ok(Self::Grid(ImageIndex::from_meta(file, meta, id)?.grid()?))
        } else {
            Ok(Self::Coded(PrimaryItem::resolve(file, meta, id, kind)?))
        }
    }
}

/// A signalled orientation property, applied in association order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Orientation {
    /// `irot`, in counterclockwise quarter turns (0 to 3).
    Rotate(u8),
    /// `imir` as in libheif 1.23.7. Zero flips top/bottom, one flips left/right.
    Mirror(u8),
}

impl Orientation {
    /// Whether libheif needs 4:4:4 before this operation on a given raster.
    /// Chroma IDs are 0 (monochrome), 1 (4:2:0), 2 (4:2:2) and 3 (4:4:4).
    pub fn needs_full_chroma(self, width: u32, height: u32, chroma: u8) -> bool {
        use Orientation::{Mirror, Rotate};
        let (x, y) = (width % 2 == 1, height % 2 == 1);
        match (chroma, self) {
            (1, Rotate(1)) => x,
            (1, Rotate(3)) => y,
            (1, Rotate(2) | Mirror(_)) => x || y,
            (2, Rotate(1 | 3)) => true,
            (2, Rotate(2)) => y,
            (2, Mirror(1)) => x,
            _ => false,
        }
    }
}

/// Image grid with coded tiles in row-major `dimg` order. Dimensions
/// describe the assembled canvas before clean aperture and orientation.
/// Properties of the grid and its tiles are retained separately.
#[derive(Debug)]
pub struct Grid<'a> {
    pub id: u32,
    pub width: u32,
    pub height: u32,
    pub rows: u32,
    pub columns: u32,
    pub tiles: Vec<PrimaryItem<'a>>,
    pub color: Option<Nclx>,
    /// Raw ICC bytes from the grid's `prof` or `rICC` colour property.
    pub icc_profile: Option<&'a [u8]>,
    pub orientation: Vec<Orientation>,
    pub clean_aperture: Option<&'a [u8]>,
    /// Number of orientation operations preceding `clap`, or zero without it.
    pub crop_index: usize,
    // Empty for grids with no child transforms. Entries follow dimg order.
    pub(super) tile_transforms: Vec<TileTransform>,
    pub pixel_depths: Option<&'a [u8]>,
    pub has_auxiliary: bool,
    pub has_alpha: bool,
}

impl<'a> Grid<'a> {
    /// Orientation operations of a child in stored row-major order, before
    /// the grid's own orientation. An out-of-range index yields no operations.
    pub fn tile_orientation(&self, index: usize) -> &[Orientation] {
        self.tile_transforms
            .get(index)
            .map_or(&[], |t| &t.orientation)
    }

    /// Number of child orientation operations before its aperture. Zero if
    /// the child has no aperture or the index is out of range.
    pub fn tile_crop_index(&self, index: usize) -> usize {
        self.tile_transforms.get(index).map_or(0, |t| t.crop_index)
    }

    /// Visible canvas dimensions after the grid's crop, rotations and mirrors.
    pub fn display_dimensions(&self) -> Result<(u32, u32)> {
        presented(
            (self.width, self.height),
            &self.orientation,
            self.crop_index,
            self.clean_aperture,
        )
    }

    /// Whether the nominal clean aperture extends beyond the image at
    /// the point where the crop is applied. Decoding normally intersects
    /// it with the image. Coverage consumers can distinguish this case
    /// from an intentionally smaller raster before scaling a mask.
    pub fn aperture_is_clipped(&self) -> Result<bool> {
        let Some(clap) = self.clean_aperture else {
            return Ok(false);
        };
        let before = self
            .orientation
            .get(..self.crop_index)
            .ok_or(Error::Invalid("grid transform order"))?;
        let (w, h) = presented((self.width, self.height), before, 0, None)?;
        let (left, top, width, height) = region_crop(w, h, clap, false)?;
        Ok(left < 0
            || top < 0
            || left + i64::from(width) > i64::from(w)
            || top + i64::from(height) > i64::from(h))
    }

    /// Common size of a decoded tile after its own transforms and before
    /// clipping to the canvas. Grid transforms are applied to the canvas.
    pub fn tile_dimensions(&self) -> Result<(u32, u32)> {
        self.validate_tiles(false)
    }

    /// Switch to coded coordinates on the parent and every child. This can
    /// fail when the coded tiles would no longer cover the grid uniformly.
    /// On error the original display transforms are retained.
    pub fn ignore_transformations(&mut self) -> Result<()> {
        self.ignore_tile_transformations()?;
        self.orientation.clear();
        self.crop_index = 0;
        self.clean_aperture = None;
        Ok(())
    }

    /// Clear only properties on the inputs, retaining the grid's own
    /// crop and orientation. The stored tiles must still have a common
    /// size and cover the same grid. On failure the grid is unchanged.
    pub fn ignore_tile_transformations(&mut self) -> Result<()> {
        self.validate_tiles(true)?;
        self.tile_transforms.clear();
        for tile in &mut self.tiles {
            tile.has_orientation = false;
            tile.has_transform = false;
            tile.clean_aperture = None;
        }
        Ok(())
    }

    fn validate_tiles(&self, stored: bool) -> Result<(u32, u32)> {
        let first = self.tiles.first().ok_or(Error::Missing("grid tile"))?;
        let mut common = None;
        for (index, tile) in self.tiles.iter().enumerate() {
            let mut size = (tile.width, tile.height);
            if size.0 == 0 || size.1 == 0 {
                return Err(Error::Missing("tile dimensions"));
            }
            if !stored && (tile.has_transform || tile.clean_aperture.is_some()) {
                size = presented(
                    size,
                    self.tile_orientation(index),
                    self.tile_crop_index(index),
                    tile.clean_aperture,
                )?;
            }
            if tile.kind != first.kind || common.replace(size).is_some_and(|prev| prev != size) {
                return Err(Error::Invalid("inconsistent grid tiles"));
            }
        }
        let (width, height) = common.ok_or(Error::Missing("tile dimensions"))?;
        if self.width.div_ceil(width) != self.columns || self.height.div_ceil(height) != self.rows {
            return Err(Error::Invalid("grid tile coverage"));
        }
        Ok((width, height))
    }

    /// Look up a tile in the stored row-major order before rotation and
    /// mirroring. Repeated references retain their individual positions.
    pub fn tile(&self, column: u32, row: u32) -> Option<&PrimaryItem<'a>> {
        if column >= self.columns || row >= self.rows {
            return None;
        }
        let index = row.checked_mul(self.columns)?.checked_add(column)?;
        self.tiles.get(index as usize)
    }

    /// Parse a grid primary. No nested grids or dependent tiles are followed.
    pub fn parse(file: &'a [u8]) -> Result<Self> {
        ImageIndex::parse(file)?.grid()
    }
}

pub(super) fn presented(
    size: (u32, u32),
    ops: &[Orientation],
    index: usize,
    aperture: Option<&[u8]>,
) -> Result<(u32, u32)> {
    let rotate = |(w, h), op: &Orientation| {
        if matches!(op, Orientation::Rotate(1 | 3)) {
            (h, w)
        } else {
            (w, h)
        }
    };
    let Some(clap) = aperture else {
        return Ok(ops.iter().fold(size, rotate));
    };
    let (before, after) = ops
        .split_at_checked(index)
        .ok_or(Error::Invalid("grid transform order"))?;
    let (w, h) = before.iter().fold(size, rotate);
    let (_, _, width, height) = grid_crop(w, h, clap)?;
    Ok(after.iter().fold((width, height), rotate))
}

#[derive(Debug, Default)]
pub(super) struct TileTransform {
    orientation: Vec<Orientation>,
    crop_index: usize,
}

#[derive(Default)]
pub(super) struct GridProperties<'a> {
    pub(super) icc_profile: Option<&'a [u8]>,
    pub(super) orientation: Vec<Orientation>,
    pub(super) crop_index: usize,
}

impl<'a> GridProperties<'a> {
    /// Keep orientation order from ipma. The primary can describe ICC colour
    /// independently of the tile's signalled YCbCr conversion matrix.
    pub(super) fn read(&mut self, p: BoxView<'a>) -> Result<bool> {
        match &p.kind {
            b"irot" | b"imir" => {
                let [value] = *p.payload else {
                    return Err(Error::Invalid("orientation size"));
                };
                let transform = match &p.kind {
                    b"irot" if value <= 3 => Orientation::Rotate(value),
                    b"imir" if value <= 1 => Orientation::Mirror(value),
                    _ => return Err(Error::Invalid("orientation")),
                };
                if self
                    .orientation
                    .iter()
                    .any(|op| std::mem::discriminant(op) == std::mem::discriminant(&transform))
                {
                    return Err(Error::Invalid("duplicate orientation property"));
                }
                self.orientation.try_reserve(1).map_err(|_| Error::Limit)?;
                self.orientation.push(transform);
                Ok(false)
            }
            b"clap" => {
                self.crop_index = self.orientation.len();
                Ok(false)
            }
            b"colr" if p.payload.starts_with(b"prof") || p.payload.starts_with(b"rICC") => {
                let profile = &p.payload[4..];
                if profile.is_empty() || self.icc_profile.replace(profile).is_some() {
                    return Err(Error::Invalid("ICC profile"));
                }
                Ok(true)
            }
            _ => Ok(false),
        }
    }
}

pub(super) fn dimensions(item: &PrimaryItem<'_>) -> Result<(u32, u32)> {
    let mut r = Reader(item.data.as_ref());
    let version = r.uint(1)?;
    let flags = r.uint(1)?;
    if version != 0 || flags > 1 {
        return Err(Error::Unsupported("grid version or flags"));
    }
    let rows = r.uint(1)? as u32 + 1;
    let columns = r.uint(1)? as u32 + 1;
    let width = r.uint(2 + flags * 2)? as u32;
    let height = r.uint(2 + flags * 2)? as u32;
    r.end()?;
    if (width, height) != (item.width, item.height) {
        return Err(Error::Invalid("grid dimensions"));
    }
    Ok((rows, columns))
}

fn positions(order: &[(u32, usize)], id: u32) -> impl Iterator<Item = usize> + '_ {
    let first = order.partition_point(|&(key, _)| key < id);
    order[first..]
        .iter()
        .take_while(move |&&(key, _)| key == id)
        .map(|&(_, i)| i)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum GridRead {
    Color,
    Alpha,
    Uncompressed,
    Directory,
}

impl<'a> ImageIndex<'a> {
    /// Check the grid descriptor and reference list without opening any codec.
    #[doc(hidden)]
    pub fn grid_inputs(&self, id: u32) -> Result<(u32, u32, Vec<u32>)> {
        let entry = self.item(id).ok_or(Error::Missing("grid item"))?;
        if &entry.kind != b"grid" {
            return Err(Error::Invalid("grid type"));
        }
        let mut header = PrimaryItem::empty(id, entry.kind);
        (header.width, header.height) = self.directory_geometry(id)?.0;
        header.data = self.raw_item_data(id, 12)?;
        let (rows, cols) = dimensions(&header)?;
        let ids: Vec<_> = self.derived_inputs(id)?.collect();
        if ids.len() != (rows * cols) as usize {
            return Err(Error::Invalid("grid tile count"));
        }
        Ok((rows, cols, ids))
    }

    /// Resolve the ordered rotations and mirrors of a coded image. If a
    /// clean aperture is present it must precede these operations. Apply
    /// the item's own transforms independently from those of its parent.
    pub fn coded_orientation(&self, id: u32) -> Result<Vec<Orientation>> {
        let (ops, crop_index) = self.coded_transforms(id)?;
        if crop_index != 0 {
            return Err(Error::Unsupported("crop after orientation"));
        }
        Ok(ops)
    }

    /// Rotations and mirrors in association order, plus the number of
    /// operations before the clean aperture. When there is no aperture
    /// this index is zero. Use [PrimaryItem::clean_aperture] for the
    /// aperture payload and [super::grid_crop] for its pixel rectangle.
    pub fn coded_transforms(&self, id: u32) -> Result<(Vec<Orientation>, usize)> {
        let item = self.item(id).ok_or(Error::Missing("coded image"))?;
        if item.protected
            || !matches!(
                &item.kind,
                b"hvc1" | b"av01" | b"avc1" | b"vvc1" | b"jpeg" | b"j2k1"
            )
        {
            return Err(Error::Unsupported("coded orientation"));
        }
        let mut seen = false;
        let mut props = GridProperties::default();
        let mut has_crop = false;
        visit_associations(required(self.meta, b"iprp")?, |target, associations| {
            if id != target {
                return Ok(());
            }
            if std::mem::replace(&mut seen, true) {
                return Err(Error::Invalid("duplicate primary association"));
            }
            associations.for_each(|p, _| {
                match &p.kind {
                    b"clap" if std::mem::replace(&mut has_crop, true) => {
                        return Err(Error::Invalid("duplicate clap"));
                    }
                    b"irot" | b"imir" | b"clap" => {
                        props.read(p)?;
                    }
                    _ => {}
                }
                Ok(())
            })
        })?;
        Ok((props.orientation, props.crop_index))
    }

    /// Resolve the primary grid and all of its image locations in one pass
    /// over iloc and one pass over ipma. Hidden tile images are valid.
    pub fn grid(&self) -> Result<Grid<'a>> {
        self.primary_grid(GridRead::Color)
    }

    fn primary_grid(&self, what: GridRead) -> Result<Grid<'a>> {
        let id = self.primary_id();
        let info = self.item(id).ok_or(Error::Missing("primary item"))?;
        if &info.kind != b"grid" || info.protected || !info.is_top_level() {
            return Err(Error::Unsupported("grid primary"));
        }
        self.read_grid(id, what)
    }

    /// A directly addressed, flat Grid. Unlike a derived graph, an alpha
    /// Grid can repeat colour tiles or carry auxC on its monochrome inputs.
    #[doc(hidden)]
    pub fn selected_grid(&self, id: u32) -> Result<Grid<'a>> {
        if id == self.primary_id() {
            return self.iso_primary_grid();
        }
        let item = self.item(id).ok_or(Error::Missing("grid item"))?;
        if &item.kind != b"grid" || item.protected {
            return Err(Error::Unsupported("selected grid"));
        }
        let grid = self.resolve_grid(id)?;
        let codec = grid.tiles.first().ok_or(Error::Missing("grid tile"))?.kind;
        if grid.has_alpha || grid.tiles.iter().any(|tile| tile.kind != codec) {
            return Err(Error::Unsupported("dependent or mixed-codec grid"));
        }
        Ok(grid)
    }

    #[doc(hidden)]
    pub fn uncompressed_grid(&self) -> Result<Grid<'a>> {
        let id = self.primary_id();
        let info = self.item(id).ok_or(Error::Missing("primary item"))?;
        if &info.kind != b"grid" || info.protected || !info.is_top_level() {
            return Err(Error::Unsupported("grid primary"));
        }
        self.read_grid(id, GridRead::Uncompressed)
    }

    // The caller checks the selected role: a visible primary, or a typed
    // gain-map auxiliary. Both use exactly the same descriptor and tile checks.
    pub(super) fn resolve_grid(&self, id: u32) -> Result<Grid<'a>> {
        self.grid_plane(id, false)
    }

    // Some writers attach an alpha item to each colour tile instead
    // of declaring a separate grid. Use the same ordered dimg positions,
    // extent budget and canvas descriptor for both planes. All tiles must
    // agree on whether colour is premultiplied in the normal Rust API.
    pub(super) fn grid_plane(&self, id: u32, tile_alpha: bool) -> Result<Grid<'a>> {
        self.read_grid(
            id,
            if tile_alpha {
                GridRead::Alpha
            } else {
                GridRead::Color
            },
        )
    }

    /// Directory-only lookup for the C handle. A valid grid descriptor
    /// may name a short edge tile. Do not pass this to a decoder without
    /// checking Grid::tile_dimensions, even when the canvas looks aligned.
    #[doc(hidden)]
    pub fn primary_grid_directory(&self) -> Result<Grid<'a>> {
        self.primary_grid(GridRead::Directory)
    }

    fn read_grid(&self, id: u32, what: GridRead) -> Result<Grid<'a>> {
        let tile_alpha = what == GridRead::Alpha;
        let uncompressed = what == GridRead::Uncompressed;
        let mut tiles = Vec::new();
        let mut primary = PrimaryItem::empty(id, *b"grid");
        let mut has_auxiliary = false;
        let mut pyramid = false;
        for edge in self.references() {
            match &edge.kind {
                b"dimg" if edge.from == id => {
                    if tiles.len() == MAX_ITEMS {
                        return Err(Error::Limit);
                    }
                    let tile = self.item(edge.to).ok_or(Error::Missing("grid tile"))?;
                    let supported = if uncompressed {
                        &tile.kind == b"unci"
                    } else {
                        matches!(&tile.kind, b"hvc1" | b"av01")
                    };
                    if tile.protected || !supported {
                        return Err(Error::Unsupported("grid tile"));
                    }
                    tiles.try_reserve(1).map_err(|_| Error::Limit)?;
                    tiles.push(PrimaryItem::empty(tile.id, tile.kind));
                }
                b"base" if edge.from == id => {
                    if pyramid
                        || !super::pyramid::base_link(
                            self.meta,
                            id as usize,
                            edge.to as usize,
                            *b"grid",
                        )?
                    {
                        return Err(Error::Unsupported("grid base"));
                    }
                    pyramid = true;
                }
                b"prem" if edge.from == id => has_auxiliary = true,
                b"auxl" if edge.to == id => has_auxiliary = true,
                _ => {}
            }
        }
        // The typed lookup also validates matching prem references, duplicate
        // children and multiple alpha items. Never drop alpha by treating all
        // auxiliary images, including depth or a gain map, as interchangeable.
        let mut has_alpha = has_auxiliary && self.alpha_image_id(id)?.is_some();
        // ID order need not match tile order. Reused IDs are legal. Index all
        // matching positions, charging even repeated extents to one byte budget.
        let mut order = Vec::new();
        order
            .try_reserve_exact(tiles.len())
            .map_err(|_| Error::Limit)?;
        order.extend(tiles.iter().enumerate().map(|(i, t)| (t.id, i)));
        order.sort_unstable();
        let mut masks = Vec::new();
        for edge in self.references() {
            let target = match &edge.kind {
                b"auxl" => edge.to,
                b"prem" | b"dimg" | b"base" => edge.from,
                _ => continue,
            };
            let Some(pos) = positions(&order, target).next() else {
                continue;
            };
            let (mask, prem) = match &edge.kind {
                b"auxl" => (edge.from, false),
                b"prem" => (edge.to, true),
                _ => return Err(Error::Unsupported("dependent grid tile")),
            };
            if id != self.primary_id()
                || has_alpha
                || self
                    .item(mask)
                    .is_none_or(|v| v.protected || v.kind != tiles[pos].kind || v.is_thumbnail)
            {
                return Err(Error::Unsupported("dependent grid tile"));
            }
            if masks.is_empty() {
                masks
                    .try_reserve_exact(tiles.len())
                    .map_err(|_| Error::Limit)?;
                masks.resize(tiles.len(), (None, None));
            }
            for i in positions(&order, target) {
                let (auxiliary, associated) = &mut masks[i];
                let slot = if prem { associated } else { auxiliary };
                if slot.replace(mask).is_some() {
                    return Err(Error::Invalid("multiple tile auxiliaries"));
                }
            }
        }
        if !masks.is_empty() {
            let mut ids = Vec::new();
            ids.try_reserve_exact(masks.len())
                .map_err(|_| Error::Limit)?;
            let associated = masks[0].1.is_some();
            for (tile, (mask, prem)) in tiles.iter_mut().zip(masks) {
                // A C client can still enumerate the directory and decode
                // individual children. Fail when requesting the actual
                // alpha plane, before allocating a partially filled canvas.
                let Some(mask) = mask else {
                    if self.libheif_grid_alpha && !uncompressed && !tile_alpha && prem.is_none() {
                        continue;
                    }
                    return Err(Error::Unsupported("partial tile alpha"));
                };
                if prem.is_some_and(|id| id != mask) {
                    return Err(Error::Invalid("premultiplied tile alpha reference"));
                }
                if prem.is_some() != associated && (!self.libheif_grid_alpha || uncompressed) {
                    return Err(Error::Unsupported("mixed grid alpha association"));
                }
                if positions(&order, mask).next().is_some() {
                    return Err(Error::Invalid("alpha used as colour tile"));
                }
                ids.push(mask);
                if tile_alpha {
                    tile.id = mask;
                }
            }
            ids.sort_unstable();
            ids.dedup();
            for &mask in &ids {
                if !super::is_alpha_type(self.auxiliary_type(mask)?) {
                    return Err(Error::Unsupported("non-alpha tile auxiliary"));
                }
            }
            for edge in self.references() {
                let target = match &edge.kind {
                    b"auxl" => edge.to,
                    b"prem" | b"base" | b"dimg" => edge.from,
                    _ => continue,
                };
                if ids.binary_search(&target).is_ok() {
                    return Err(Error::Unsupported("dependent tile alpha"));
                }
            }
            has_alpha = !tile_alpha;
            has_auxiliary = !tile_alpha;
        } else if tile_alpha {
            return Err(Error::Missing("tile alpha"));
        }
        if tile_alpha {
            order.clear();
            order.extend(tiles.iter().enumerate().map(|(i, t)| (t.id, i)));
            order.sort_unstable();
        }
        let mut budget = MAX_ITEM_BYTES;
        visit_locations(self.meta, |current, location| {
            if current as u32 == id {
                if !primary.data.is_empty() {
                    return Err(Error::Invalid("duplicate grid location"));
                }
                // A grid descriptor is exactly 8 or 12 bytes.
                primary.data = location.load(self.file, self.meta, &mut 12)?;
            }
            for i in positions(&order, current as u32) {
                if !tiles[i].data.is_empty() {
                    return Err(Error::Invalid("duplicate tile location"));
                }
                tiles[i].data = location.load(self.file, self.meta, &mut budget)?;
            }
            Ok(())
        })?;
        let mut properties = GridProperties::default();
        let mut tile_transforms = Vec::new();
        visit_associations(required(self.meta, b"iprp")?, |current, assoc| {
            if current == id {
                primary.properties(assoc, Some(&mut properties))?;
            }
            for i in positions(&order, current) {
                let mut child = GridProperties::default();
                tiles[i].properties(assoc, Some(&mut child))?;
                if !child.orientation.is_empty() {
                    if tile_transforms.is_empty() {
                        tile_transforms
                            .try_reserve_exact(tiles.len())
                            .map_err(|_| Error::Limit)?;
                        tile_transforms.resize_with(tiles.len(), TileTransform::default);
                    }
                    tile_transforms[i] = TileTransform {
                        orientation: child.orientation,
                        crop_index: child.crop_index,
                    };
                }
            }
            Ok(())
        })?;
        if primary.width == 0 || primary.data.is_empty() {
            return Err(Error::Missing("grid dimensions or descriptor"));
        }
        let (rows, columns) = dimensions(&primary)?;
        if tiles.len() != (rows * columns) as usize {
            return Err(Error::Invalid("grid tile count"));
        }
        if tiles.iter().any(|tile| tile.data.is_empty()) {
            return Err(Error::Missing("tile data"));
        }
        let grid = Grid {
            id,
            width: primary.width,
            height: primary.height,
            rows,
            columns,
            tiles,
            color: if tile_alpha { None } else { primary.color },
            icc_profile: if tile_alpha {
                None
            } else {
                properties.icc_profile
            },
            orientation: properties.orientation,
            clean_aperture: primary.clean_aperture,
            crop_index: properties.crop_index,
            tile_transforms,
            pixel_depths: if tile_alpha {
                None
            } else {
                primary.pixel_depths
            },
            has_auxiliary,
            has_alpha,
        };
        // The uncompressed reader checks coverage itself: libheif permits
        // additional rows or columns entirely outside an unci canvas.
        if matches!(what, GridRead::Color | GridRead::Alpha) {
            grid.tile_dimensions()?;
        }
        grid.display_dimensions()?;
        Ok(grid)
    }
}
