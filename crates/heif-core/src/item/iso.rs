// SPDX-License-Identifier: LGPL-3.0-or-later
//! ISO 21496-1 gain-map metadata in a HEIF tone-mapped image item.
use super::{
    DerivedComponents, DerivedImage, Error, Grid, ImageIndex, MAX_ITEM_BYTES, Orientation,
    PrimaryImage, PrimaryItem, Reader, Result, grid::GridProperties, item_data, required,
    visit_associations,
};

// One version byte, two version words, flags, two headrooms and at
// most three sets of five fractions. Version zero has no trailing data.
pub(super) const MAX_TMAP_BYTES: usize = 6 + (2 + 3 * 5) * 8;
// Unknown writer versions can append fields after the complete v0 prefix.
// Cap even fragmented payloads before allocating storage for the extents.
const MAX_EXTENSIBLE_TMAP_BYTES: usize = 64 * 1024;

/// A display rendition of the primary image. The gain texture itself is
/// data for rendering and is never a display choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IsoRendition {
    Base,
    Alternate,
}

impl ImageIndex<'_> {
    /// Read the relative order of the primary and its ISO tone map in an
    /// `altr` entity group. Other members (including tracks) are ignored.
    /// None means no explicit preference. This does not decode either image.
    pub fn iso_rendition_order(&self) -> Result<Option<[IsoRendition; 2]>> {
        use IsoRendition::{Alternate, Base};
        let Some((tmap, _)) = self.tmap_pair()? else {
            return Ok(None);
        };
        let Some(groups) = super::unique(self.meta, b"grpl")? else {
            return Ok(None);
        };
        let mut order = None;
        let mut remaining = super::MAX_ITEMS;
        for group in super::children(groups) {
            let group = group?;
            if &group.kind != b"altr" {
                continue;
            }
            let mut r = Reader(group.payload);
            r.full(0, 0)?;
            let _group_id = r.uint(4)?;
            let count = r.uint(4)?;
            remaining = remaining.checked_sub(count).ok_or(Error::Limit)?;
            let (mut base_at, mut alt_at) = (None, None);
            for pos in 0..count {
                let id = r.uint(4)? as u32;
                if (id == self.primary_id() && base_at.replace(pos).is_some())
                    || (id == tmap && alt_at.replace(pos).is_some())
                {
                    return Err(Error::Invalid("duplicate ISO alternative"));
                }
            }
            r.end()?;
            if let (Some(base), Some(alt)) = (base_at, alt_at) {
                let current = if alt < base {
                    [Alternate, Base]
                } else {
                    [Base, Alternate]
                };
                if order.is_some_and(|old| old != current) {
                    return Err(Error::Invalid("conflicting ISO alternatives"));
                }
                order = Some(current);
            }
        }
        Ok(order)
    }

    /// Select the signalled rendition for a reader capable of tone mapping.
    /// A hidden tone map, missing `tmap` brand or missing `altr` pair selects
    /// the base. This metadata query does not imply a supported gain codec or
    /// validate the pixel payload. Explicit gain readers remain independent.
    pub fn preferred_iso_rendition(&self) -> Result<IsoRendition> {
        let ty = crate::FileType::parse(self.file).map_err(|_| Error::Invalid("file type"))?;
        if ty.major_brand != *b"tmap" && !ty.compatible_brands().any(|b| b == *b"tmap") {
            return Ok(IsoRendition::Base);
        }
        let Some((tmap, _)) = self.tmap_pair()? else {
            return Ok(IsoRendition::Base);
        };
        if self.item(tmap).is_none_or(|i| i.hidden) {
            return Ok(IsoRendition::Base);
        }
        Ok(self
            .iso_rendition_order()?
            .map_or(IsoRendition::Base, |pair| pair[0]))
    }
}

/// ISO 21496-1 metadata. Headroom and gain limits are log2 values.
/// For a single parameter set each array repeats the same value for R, G and B.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IsoGainMapMetadata {
    pub base_hdr_headroom: f64,
    pub alternate_hdr_headroom: f64,
    pub use_base_colour_space: bool,
    /// Number of parameter sets, independent of the coded image's plane count.
    pub channels: u8,
    pub gain_map_min: [f64; 3],
    pub gain_map_max: [f64; 3],
    pub gamma: [f64; 3],
    pub base_offset: [f64; 3],
    pub alternate_offset: [f64; 3],
}

pub(super) fn tmap_flags(r: &mut Reader<'_>) -> Result<usize> {
    let (flags, writer) = tmap_header(r)?;
    if writer != 0 {
        return Err(Error::Unsupported("tmap version"));
    }
    Ok(flags)
}

fn tmap_header(r: &mut Reader<'_>) -> Result<(usize, usize)> {
    if r.uint(1)? != 0 || r.uint(2)? != 0 {
        return Err(Error::Unsupported("tmap version"));
    }
    let writer = r.uint(2)?;
    let flags = r.uint(1)?;
    if flags & 0x3f != 0 {
        return Err(Error::Invalid("tmap reserved bits"));
    }
    Ok((flags, writer))
}

impl IsoGainMapMetadata {
    /// Read a complete version-zero HEIF `tmap` item payload (including
    /// the leading item version). The minimum reader version must be zero.
    /// Newer writers can append extension fields after all required fractions.
    /// Parsing retains the known fields only, not the extension bytes.
    pub fn parse_tmap(payload: &[u8]) -> Result<Self> {
        if payload.len() > MAX_EXTENSIBLE_TMAP_BYTES {
            return Err(Error::Limit);
        }
        let mut r = Reader(payload);
        let (flags, writer) = tmap_header(&mut r)?;
        if writer == 0 && payload.len() > MAX_TMAP_BYTES {
            return Err(Error::Limit);
        }
        // Every numerator has its own unsigned denominator. Read the
        // signed fields as two's complement, retaining exact integer
        // pairs for the min/max comparison (even near the i32 limits).
        let mut fraction = |signed: bool| -> Result<(i64, i64)> {
            let bits = r.uint(4)? as u32;
            let n = if signed {
                i64::from(bits as i32)
            } else {
                i64::from(bits)
            };
            let d = r.uint(4)? as i64;
            if d == 0 {
                return Err(Error::Invalid("tmap denominator"));
            }
            Ok((n, d))
        };
        let value = |(n, d): (i64, i64)| n as f64 / d as f64;
        let mut result = Self {
            base_hdr_headroom: value(fraction(false)?),
            alternate_hdr_headroom: value(fraction(false)?),
            use_base_colour_space: flags & 0x40 != 0,
            channels: if flags & 0x80 == 0 { 1 } else { 3 },
            gain_map_min: [0.; 3],
            gain_map_max: [0.; 3],
            gamma: [0.; 3],
            base_offset: [0.; 3],
            alternate_offset: [0.; 3],
        };
        for c in 0..usize::from(result.channels) {
            let min = fraction(true)?;
            let max = fraction(true)?;
            let gamma = fraction(false)?;
            if min.0 * max.1 > max.0 * min.1 || gamma.0 == 0 {
                return Err(Error::Invalid("tmap gain range or gamma"));
            }
            result.gain_map_min[c] = value(min);
            result.gain_map_max[c] = value(max);
            result.gamma[c] = value(gamma);
            result.base_offset[c] = value(fraction(true)?);
            result.alternate_offset[c] = value(fraction(true)?);
        }
        if writer == 0 {
            r.end()?;
        }
        if result.channels == 1 {
            for values in [
                &mut result.gain_map_min,
                &mut result.gain_map_max,
                &mut result.gamma,
                &mut result.base_offset,
                &mut result.alternate_offset,
            ] {
                let mono = values[0];
                values.fill(mono);
            }
        }
        Ok(result)
    }
}

/// An AV1 or HEVC gain-map input to a tone-mapped variant of the primary image.
#[derive(Debug)]
pub struct IsoGainMap<'a, I = PrimaryImage<'a>> {
    pub id: u32,
    pub tmap_id: u32,
    pub metadata: IsoGainMapMetadata,
    /// Colour signals of the alternate rendition on the tmap item.
    /// These are independent of the gain image's encoding.
    pub alternate_color: Option<super::Nclx>,
    pub alternate_icc_profile: Option<&'a [u8]>,
    pub image: I,
    /// Applied in association order. For grids this repeats the grid orientation.
    pub orientation: Vec<Orientation>,
    /// Count of orientation operations before the root clean aperture.
    pub crop_index: usize,
}

impl IsoGainMap<'_> {
    /// Gain dimensions after applying each crop, rotation and mirror.
    pub fn display_dimensions(&self) -> Result<(u32, u32)> {
        match &self.image {
            PrimaryImage::Grid(grid) => grid.display_dimensions(),
            PrimaryImage::Coded(item) => super::grid::presented(
                (item.width, item.height),
                &self.orientation,
                self.crop_index,
                item.clean_aperture,
            ),
        }
    }
}

impl IsoGainMap<'_, DerivedImage<'_>> {
    /// The displayed size of the gain graph's root.
    pub fn display_dimensions(&self) -> Result<(u32, u32)> {
        Ok(self.image.root().display_size)
    }
}

struct Texture<I> {
    image: I,
    orientation: Vec<Orientation>,
    crop_index: usize,
    codec: [u8; 4],
}

// The decoder also checks the sequence header against av1C. Here enforce
// container consistency without examining or copying the coded OBUs.
fn av1_header<'a>(item: &PrimaryItem<'a>) -> Result<&'a [u8]> {
    let header = item
        .av1_config
        .and_then(|c| c.get(..4))
        .ok_or(Error::Missing("tmap av1C"))?;
    // AV1CodecConfigurationRecord reserves the high three bits and the
    // low nibble when initial_presentation_delay_present is clear.
    if header[0] != 0x81 || !matches!(header[3], 0 | 0x10..=0x1f) || item.hevc_config.is_some() {
        return Err(Error::Invalid("tmap AV1 configuration"));
    }
    Ok(header)
}

impl<'a> ImageIndex<'a> {
    /// Resolve a coded AV1/HEVC base or a grid for ISO gain-map decoding.
    /// A single coded image is presented as a 1×1 grid with the same item
    /// ID. Apply the canvas crop, orientation, ICC and auxiliary images only
    /// once, after decoding the tiles. This does not require a tone map.
    /// Call [Self::iso_gain_map] separately to select the gain rendition.
    pub fn iso_primary_grid(&self) -> Result<Grid<'a>> {
        let id = self.primary_id();
        let base = self.item(id).ok_or(Error::Missing("tmap base"))?;
        if !base.is_top_level() || base.protected {
            return Err(Error::Unsupported("tmap image role"));
        }
        if &base.kind == b"grid" {
            return self.iso_grid(id);
        }
        let mut has_auxiliary = false;
        for edge in self.references() {
            match &edge.kind {
                b"base" | b"dimg" if edge.from == id => {
                    return Err(Error::Unsupported("dependent tmap input"));
                }
                b"prem" if edge.from == id => has_auxiliary = true,
                b"auxl" if edge.to == id => has_auxiliary = true,
                _ => {}
            }
        }
        let has_alpha = has_auxiliary && self.alpha_image_id(id)?.is_some();
        self.coded_grid(id, base.kind, has_auxiliary, has_alpha)
    }

    /// Resolve an AV1 primary's alpha plane as a single-level grid or as
    /// one coded tile. Does not follow other auxiliary or nested references.
    pub fn avif_alpha_grid(&self) -> Result<Option<Grid<'a>>> {
        self.alpha_grid(*b"av01")
    }

    /// Resolve the HEVC primary's alpha coverage at its own bit depth.
    /// The mask can be one coded image, an independent single-level grid
    /// or one matching mask per colour tile. No nested grids are followed.
    pub fn heic_alpha_grid(&self) -> Result<Option<Grid<'a>>> {
        self.alpha_grid(*b"hvc1")
    }

    fn alpha_grid(&self, codec: [u8; 4]) -> Result<Option<Grid<'a>>> {
        let primary = self.primary_id();
        let base = self.item(primary).ok_or(Error::Missing("primary item"))?;
        let tiled = &base.kind == b"grid";
        let codec_matches = if tiled {
            self.references()
                .filter(|r| &r.kind == b"dimg" && r.from == primary)
                .all(|r| self.item(r.to).is_some_and(|tile| tile.kind == codec))
        } else {
            base.kind == codec
        };
        if !base.is_top_level() || base.protected || !codec_matches {
            return Err(Error::Unsupported("alpha primary codec or role"));
        }
        if let Some(id) = self.alpha_image_id(primary)? {
            return self.alpha_grid_for(id, codec).map(Some);
        }
        if tiled && self.grid()?.has_alpha {
            let grid = self.grid_plane(primary, true)?;
            if grid.has_auxiliary || grid.tiles.iter().any(|tile| tile.kind != codec) {
                return Err(Error::Unsupported("dependent or mixed-codec alpha grid"));
            }
            return Ok(Some(grid));
        }
        Ok(None)
    }

    pub(super) fn alpha_grid_for(&self, id: u32, codec: [u8; 4]) -> Result<Grid<'a>> {
        let info = self.item(id).ok_or(Error::Missing("alpha image"))?;
        if info.protected || info.is_thumbnail {
            return Err(Error::Unsupported("alpha image role"));
        }
        let grid = if info.kind == codec {
            self.coded_grid(id, info.kind, false, false)?
        } else if &info.kind == b"grid" {
            self.iso_grid(id)?
        } else {
            return Err(Error::Unsupported("alpha image codec"));
        };
        if grid.has_auxiliary || grid.tiles.iter().any(|tile| tile.kind != codec) {
            return Err(Error::Unsupported("dependent or mixed-codec alpha grid"));
        }
        Ok(grid)
    }

    fn coded_grid(
        &self,
        id: u32,
        kind: [u8; 4],
        has_auxiliary: bool,
        has_alpha: bool,
    ) -> Result<Grid<'a>> {
        let (mut item, props) = self.iso_coded(id, kind)?;
        item.has_transform = false;
        item.has_orientation = false;
        Ok(Grid {
            id,
            width: item.width,
            height: item.height,
            rows: 1,
            columns: 1,
            color: item.color,
            icc_profile: props.icc_profile,
            orientation: props.orientation,
            crop_index: props.crop_index,
            tile_transforms: Vec::new(),
            clean_aperture: item.clean_aperture.take(),
            pixel_depths: item.pixel_depths,
            has_auxiliary,
            has_alpha,
            tiles: vec![item],
        })
    }

    fn iso_coded(&self, id: u32, kind: [u8; 4]) -> Result<(PrimaryItem<'a>, GridProperties<'a>)> {
        if !matches!(&kind, b"hvc1" | b"av01") {
            return Err(Error::Unsupported("tmap input codec"));
        }
        let mut props = GridProperties::default();
        let mut item = PrimaryItem::from_properties(self.meta, id, kind, Some(&mut props))?;
        if &kind == b"av01" {
            av1_header(&item)?;
        }
        item.data = item_data(self.file, self.meta, id as usize, MAX_ITEM_BYTES)?;
        Ok((item, props))
    }

    fn iso_grid(&self, id: u32) -> Result<Grid<'a>> {
        let grid = self.resolve_grid(id)?;
        let first = &grid.tiles[0];
        if &first.kind == b"av01" {
            let header = av1_header(first)?;
            for tile in &grid.tiles {
                // Geometry (including the child's own transform) has been
                // checked by resolve_grid. The packed and planar alpha
                // paths consume this same layout as the ISO base path.
                if av1_header(tile)? != header
                    || tile.color != first.color
                    || tile.pixel_depths != first.pixel_depths
                {
                    return Err(Error::Invalid("inconsistent AVIF tone map tiles"));
                }
            }
        }
        Ok(grid)
    }

    /// Resolve the unique `tmap` whose first `dimg` input is the primary.
    /// The second input is the gain map, even in the absence of `auxC`
    /// or XMP. This is explicit selection, not automatic rendition preference.
    pub fn iso_gain_map(&self) -> Result<Option<IsoGainMap<'a>>> {
        self.iso_map(|id, kind, _| {
            if &kind == b"grid" {
                let grid = self.iso_grid(id)?;
                Ok(Texture {
                    codec: grid.tiles[0].kind,
                    orientation: grid.orientation.clone(),
                    crop_index: grid.crop_index,
                    image: PrimaryImage::Grid(grid),
                })
            } else {
                let (item, props) = self.iso_coded(id, kind)?;
                Ok(Texture {
                    codec: kind,
                    orientation: props.orientation,
                    crop_index: props.crop_index,
                    image: PrimaryImage::Coded(item),
                })
            }
        })
    }

    /// Resolve the primary and its independent alpha and ISO or Apple gain
    /// texture under one expanded work budget. Coded, Grid and identity roots
    /// are supported. The graphs must be disjoint. An ambiguous gain source,
    /// an unrelated auxiliary or a per-tile alpha association is an error.
    /// This resolves the stored image inputs without decoding pixels. Use
    /// the typed gain-map methods to read the corresponding calibration.
    pub fn derived_components(&self) -> Result<DerivedComponents<DerivedImage<'a>>> {
        let apple = self.apple_gain_id()?;
        let iso = self.iso_map(|id, _, bytes| {
            if apple.is_some() {
                return Err(Error::Unsupported("multiple gain map profiles"));
            }
            let (graphs, gain) = self.graphs_with_gain(id, Some(bytes))?;
            Ok(Texture {
                codec: gain.nodes()[0].item.kind,
                orientation: gain.root().orientation.clone(),
                crop_index: gain.root().crop_index,
                image: (graphs, gain),
            })
        })?;
        let (graphs, gain) = if let Some(map) = iso {
            let (graphs, gain) = map.image;
            (graphs, Some(gain))
        } else if let Some(id) = apple {
            let (graphs, gain) = self.graphs_with_gain(id, None)?;
            (graphs, Some(gain))
        } else {
            (self.primary_graphs(None)?, None)
        };
        Ok(DerivedComponents {
            base: graphs.base,
            alpha: graphs.alpha,
            gain,
            premultiplied: graphs.premultiplied,
        })
    }

    /// Whether the primary's gain texture is an identity or a nested grid.
    /// This is a routing hint. Resolve the graph to validate all references.
    pub fn has_derived_gain(&self) -> bool {
        matches!(self.tmap_pair(), Ok(Some((_, id))) if self.is_nested_derived(id))
    }

    /// Resolve a gain image that is an identity or a nested grid. For
    /// ordinary coded or single-level gain images use [Self::iso_gain_map].
    /// The base, its alpha and the gain have a joint resource budget.
    pub fn derived_iso_gain_map(&self) -> Result<Option<IsoGainMap<'a, DerivedImage<'a>>>> {
        let Some((_, id)) = self.tmap_pair()? else {
            return Ok(None);
        };
        if !self.is_nested_derived(id) {
            return Ok(None);
        }
        self.iso_map(|id, _, bytes| {
            let image = self.derived_gain_graph(id, Some(bytes))?;
            Ok(Texture {
                codec: image.nodes()[0].item.kind,
                orientation: image.root().orientation.clone(),
                crop_index: image.root().crop_index,
                image,
            })
        })
    }

    fn iso_map<I>(
        &self,
        load: impl FnOnce(u32, [u8; 4], usize) -> Result<Texture<I>>,
    ) -> Result<Option<IsoGainMap<'a, I>>> {
        let Some((tmap_id, id)) = self.tmap_pair()? else {
            return Ok(None);
        };
        let base = self
            .item(self.primary_id())
            .ok_or(Error::Missing("tmap base"))?;
        let info = self.item(id).ok_or(Error::Missing("tmap gain map"))?;
        if !base.is_top_level() || base.protected || info.protected || info.is_thumbnail {
            return Err(Error::Unsupported("tmap image role"));
        }
        for edge in self.references() {
            let bad = match &edge.kind {
                b"auxl" => edge.to == id,
                b"base" | b"prem" => edge.from == id || edge.from == tmap_id,
                b"dimg" => edge.from == id && !matches!(&info.kind, b"grid" | b"iden"),
                _ => false,
            };
            if bad {
                return Err(Error::Unsupported("dependent tmap input"));
            }
        }
        let data = item_data(
            self.file,
            self.meta,
            tmap_id as usize,
            MAX_EXTENSIBLE_TMAP_BYTES,
        )?;
        let metadata = IsoGainMapMetadata::parse_tmap(&data)?;
        // Support only a tmap with no additional geometric transform.
        // Base and gain inputs each carry their own orientation.
        let mut variant = PrimaryItem::empty(tmap_id, *b"tmap");
        let mut extra = GridProperties::default();
        let mut primary = PrimaryItem::empty(base.id, base.kind);
        let mut base_props = GridProperties::default();
        visit_associations(required(self.meta, b"iprp")?, |current, assoc| {
            if current == tmap_id {
                variant.properties(assoc, Some(&mut extra))?;
            } else if current == base.id {
                primary.properties(assoc, Some(&mut base_props))?;
            }
            Ok(())
        })?;
        if variant.clean_aperture.is_some()
            || extra
                .orientation
                .iter()
                .any(|op| *op != Orientation::Rotate(0))
        {
            return Err(Error::Unsupported("tmap transform"));
        }
        if variant.width != 0 {
            // A derived image consumes its input after the input's own
            // geometric operations, including quarter turns.
            let size = super::grid::presented(
                (primary.width, primary.height),
                &base_props.orientation,
                base_props.crop_index,
                primary.clean_aperture,
            )?;
            if size != (variant.width, variant.height) {
                return Err(Error::Invalid("tmap dimensions"));
            }
        }
        let Texture {
            image,
            orientation,
            crop_index,
            codec,
        } = load(id, info.kind, data.len())?;
        if self.is_nested_derived(base.id) {
            let mut remaining = super::MAX_ITEMS;
            self.check_derived_codec(base.id, codec, 0, &mut remaining)?;
        } else if &base.kind == b"grid" {
            let mut tiles = self
                .references()
                .filter(|r| &r.kind == b"dimg" && r.from == base.id);
            if !tiles.all(|r| self.item(r.to).is_some_and(|tile| tile.kind == codec)) {
                return Err(Error::Unsupported("mixed tmap codecs"));
            }
        } else if base.kind != codec {
            return Err(Error::Unsupported("mixed tmap codecs"));
        }
        Ok(Some(IsoGainMap {
            id,
            tmap_id,
            metadata,
            alternate_color: variant.color,
            alternate_icc_profile: extra.icc_profile,
            image,
            orientation,
            crop_index,
        }))
    }
}
