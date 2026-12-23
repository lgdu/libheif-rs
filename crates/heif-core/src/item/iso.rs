// SPDX-License-Identifier: LGPL-3.0-or-later
//! ISO 21496-1 gain-map metadata in a HEIF tone-mapped image item.
use super::{
    Error, ImageIndex, MAX_ITEM_BYTES, Orientation, PrimaryImage, PrimaryItem, Reader, Result,
    grid::GridProperties, item_data, required, visit_associations,
};

// One version byte, two version words, flags, two headrooms and at
// most three sets of five fractions. Version zero has no trailing data.
pub(super) const MAX_TMAP_BYTES: usize = 6 + (2 + 3 * 5) * 8;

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
    if r.uint(1)? != 0 || r.uint(2)? != 0 || r.uint(2)? != 0 {
        return Err(Error::Unsupported("tmap version"));
    }
    let flags = r.uint(1)?;
    if flags & 0x3f != 0 {
        return Err(Error::Invalid("tmap reserved bits"));
    }
    Ok(flags)
}

impl IsoGainMapMetadata {
    /// Read a complete version-zero HEIF `tmap` item payload (including
    /// the leading item version). Reject draft flag layouts and extensions.
    pub fn parse_tmap(payload: &[u8]) -> Result<Self> {
        let mut r = Reader(payload);
        let flags = tmap_flags(&mut r)?;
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
        r.end()?;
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

/// A HEVC gain-map input to a tone-mapped variant of the primary image.
#[derive(Debug)]
pub struct IsoGainMap<'a> {
    pub id: u32,
    pub tmap_id: u32,
    pub metadata: IsoGainMapMetadata,
    /// Colour signals of the alternate rendition on the tmap item.
    /// These are independent of the gain image's encoding.
    pub alternate_color: Option<super::Nclx>,
    pub alternate_icc_profile: Option<&'a [u8]>,
    pub image: PrimaryImage<'a>,
    /// Applied in association order. For grids this repeats the grid orientation.
    pub orientation: Vec<Orientation>,
}

impl<'a> ImageIndex<'a> {
    /// Resolve the unique `tmap` whose first `dimg` input is the primary.
    /// The second input is the gain map, even in the absence of `auxC`
    /// or XMP. This is explicit selection, not automatic rendition preference.
    pub fn iso_gain_map(&self) -> Result<Option<IsoGainMap<'a>>> {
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
                b"dimg" => edge.from == id && &info.kind != b"grid",
                _ => false,
            };
            if bad {
                return Err(Error::Unsupported("dependent tmap input"));
            }
        }
        let data = item_data(self.file, self.meta, tmap_id as usize, MAX_TMAP_BYTES)?;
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
            if primary.clean_aperture.is_some() {
                return Err(Error::Unsupported("tmap base crop"));
            }
            let mut size = (primary.width, primary.height);
            for op in base_props.orientation {
                if matches!(op, Orientation::Rotate(1 | 3)) {
                    size = (size.1, size.0);
                }
            }
            if size != (variant.width, variant.height) {
                return Err(Error::Invalid("tmap dimensions"));
            }
        }
        let (image, orientation) = match &info.kind {
            b"grid" => {
                let grid = self.resolve_grid(id)?;
                if &grid.tiles[0].kind != b"hvc1" {
                    return Err(Error::Unsupported("tmap tile codec"));
                }
                let orientation = grid.orientation.clone();
                (PrimaryImage::Grid(grid), orientation)
            }
            b"hvc1" => {
                let mut extra = GridProperties::default();
                let mut item =
                    PrimaryItem::from_properties(self.meta, id, info.kind, Some(&mut extra))?;
                item.data = item_data(self.file, self.meta, id as usize, MAX_ITEM_BYTES)?;
                (PrimaryImage::Coded(item), extra.orientation)
            }
            _ => return Err(Error::Unsupported("tmap gain map codec")),
        };
        Ok(Some(IsoGainMap {
            id,
            tmap_id,
            metadata,
            alternate_color: variant.color,
            alternate_icc_profile: extra.icc_profile,
            image,
            orientation,
        }))
    }
}
