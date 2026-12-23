// SPDX-License-Identifier: LGPL-3.0-or-later
//! Resolve a grid without decoding its pictures or allocating a canvas.
use super::{
    Error, ImageIndex, MAX_ITEM_BYTES, MAX_ITEMS, Nclx, PrimaryItem, Reader, Result, item_type,
    metadata, required, visit_associations, visit_locations,
};
use crate::BoxView;

/// An independently coded image or a one-level grid of coded tiles.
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
    pub pixel_depths: Option<&'a [u8]>,
    pub has_auxiliary: bool,
    pub has_alpha: bool,
}

impl<'a> Grid<'a> {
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

#[derive(Default)]
pub(super) struct GridProperties<'a> {
    pub(super) icc_profile: Option<&'a [u8]>,
    pub(super) orientation: Vec<Orientation>,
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
                self.orientation.try_reserve(1).map_err(|_| Error::Limit)?;
                self.orientation.push(transform);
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

fn dimensions(item: &PrimaryItem<'_>) -> Result<(u32, u32)> {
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

impl<'a> ImageIndex<'a> {
    /// Resolve the ordered rotations and mirrors of a coded image. If a
    /// clean aperture is present it must precede these operations. Apply
    /// the item's own transforms independently from those of its parent.
    pub fn coded_orientation(&self, id: u32) -> Result<Vec<Orientation>> {
        let item = self.item(id).ok_or(Error::Missing("coded image"))?;
        if item.protected || !matches!(&item.kind, b"hvc1" | b"av01") {
            return Err(Error::Unsupported("coded orientation"));
        }
        let mut seen = false;
        let mut props = GridProperties::default();
        visit_associations(required(self.meta, b"iprp")?, |target, associations| {
            if id != target {
                return Ok(());
            }
            if std::mem::replace(&mut seen, true) {
                return Err(Error::Invalid("duplicate primary association"));
            }
            associations.for_each(|p, _| {
                match &p.kind {
                    b"irot" | b"imir" => {
                        props.read(p)?;
                    }
                    b"clap" if !props.orientation.is_empty() => {
                        return Err(Error::Unsupported("crop after orientation"));
                    }
                    _ => {}
                }
                Ok(())
            })
        })?;
        Ok(props.orientation)
    }

    /// Resolve the primary grid and all of its image locations in one pass
    /// over iloc and one pass over ipma. Hidden tile images are valid.
    pub fn grid(&self) -> Result<Grid<'a>> {
        let id = self.primary_id();
        let info = self.item(id).ok_or(Error::Missing("primary item"))?;
        if &info.kind != b"grid" || info.protected || !info.is_top_level() {
            return Err(Error::Unsupported("grid primary"));
        }
        self.resolve_grid(id)
    }

    // The caller checks the selected role: a visible primary, or a typed
    // gain-map auxiliary. Both use exactly the same descriptor and tile checks.
    pub(super) fn resolve_grid(&self, id: u32) -> Result<Grid<'a>> {
        self.grid_plane(id, false)
    }

    // Some writers attach an alpha item to each colour tile instead
    // of declaring a separate grid. Use the same ordered dimg positions,
    // extent budget and canvas descriptor for both planes. All tiles must
    // agree on whether colour is premultiplied.
    pub(super) fn grid_plane(&self, id: u32, tile_alpha: bool) -> Result<Grid<'a>> {
        let mut tiles = Vec::new();
        let mut primary = PrimaryItem::empty(id, *b"grid");
        let mut has_auxiliary = false;
        for edge in self.references() {
            match &edge.kind {
                b"dimg" if edge.from == id => {
                    if tiles.len() == MAX_ITEMS {
                        return Err(Error::Limit);
                    }
                    let tile = self.item(edge.to).ok_or(Error::Missing("grid tile"))?;
                    if tile.protected || !matches!(&tile.kind, b"hvc1" | b"av01") {
                        return Err(Error::Unsupported("grid tile"));
                    }
                    tiles.try_reserve(1).map_err(|_| Error::Limit)?;
                    tiles.push(PrimaryItem::empty(tile.id, tile.kind));
                }
                b"base" if edge.from == id => return Err(Error::Unsupported("grid base")),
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
                let mask = mask.ok_or(Error::Unsupported("partial tile alpha"))?;
                if prem.is_some_and(|id| id != mask) {
                    return Err(Error::Invalid("premultiplied tile alpha reference"));
                }
                if prem.is_some() != associated {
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
        visit_associations(required(self.meta, b"iprp")?, |current, assoc| {
            if current == id {
                primary.properties(assoc, Some(&mut properties))?;
            }
            for i in positions(&order, current) {
                tiles[i].properties(assoc, Some(&mut GridProperties::default()))?;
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
        let first = &tiles[0]; // Both dimensions are stored minus one.
        if first.width == 0 || first.height == 0 {
            return Err(Error::Missing("tile dimensions"));
        }
        if primary.width.div_ceil(first.width) != columns
            || primary.height.div_ceil(first.height) != rows
        {
            return Err(Error::Invalid("grid tile coverage"));
        }
        for tile in &tiles {
            if tile.data.is_empty() {
                return Err(Error::Missing("tile data"));
            }
            if tile.width != first.width || tile.height != first.height || tile.kind != first.kind {
                return Err(Error::Invalid("inconsistent grid tiles"));
            }
        }
        Ok(Grid {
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
            pixel_depths: if tile_alpha {
                None
            } else {
                primary.pixel_depths
            },
            has_auxiliary,
            has_alpha,
        })
    }
}
