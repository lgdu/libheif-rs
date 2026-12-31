// SPDX-License-Identifier: LGPL-3.0-or-later
//! Resolve an Apple gain-map auxiliary without decoding the base image.
use super::{
    DerivedImage, Error, ImageIndex, MAX_ITEM_BYTES, MAX_ITEMS, Orientation, PrimaryImage,
    PrimaryItem, Result, grid::GridProperties, item_data, required, visit_items,
};

pub(super) const APPLE_GAIN: &[u8] = b"urn:com:apple:photo:2020:aux:hdrgainmap";
// Camera packets are typically less than 1 KiB. Bound disjoint extent
// assembly and text parsing independently of the coded image budget.
const MAX_XMP: usize = 64 * 1024;

/// A coded Apple HEVC gain map or a one-level grid of HEVC images.
/// Only the auxiliary's own orientation applies, independent of the base.
#[derive(Debug)]
pub struct AppleGainMap<'a> {
    pub id: u32,
    pub image: PrimaryImage<'a>,
    /// In association order. For a grid this repeats the grid's orientation.
    pub orientation: Vec<Orientation>,
    /// Number of rotations and mirrors before the clean aperture, or zero
    /// when the auxiliary has no aperture.
    pub crop_index: usize,
    /// Linear HDR headroom from XMP v2 or the primary's Apple MakerNote for v1.
    pub headroom: Option<f32>,
}

/// An identity or nested grid carrying an Apple HEVC gain map.
#[derive(Debug)]
pub struct DerivedAppleGainMap<'a> {
    /// The root holds the auxiliary's own transforms and displayed size.
    pub image: DerivedImage<'a>,
    /// Linear HDR headroom from the root's XMP v2 or Apple MakerNote for v1.
    pub headroom: Option<f32>,
}

impl<'a> ImageIndex<'a> {
    pub(super) fn apple_gain_id(&self) -> Result<Option<u32>> {
        let base = self.primary_id();
        if !self.item(base).is_some_and(|item| item.is_top_level()) {
            return Err(Error::Unsupported("gain map primary"));
        }
        let mut map = None;
        for id in self.other_auxiliary_images(base)? {
            if self.auxiliary_type(id)? == APPLE_GAIN && map.replace(id).is_some() {
                return Err(Error::Invalid("multiple Apple gain maps"));
            }
        }
        let Some(id) = map else { return Ok(None) };
        let info = self.item(id).ok_or(Error::Missing("gain map"))?;
        if info.protected || info.is_thumbnail {
            return Err(Error::Unsupported("gain map role"));
        }
        Ok(Some(id))
    }

    /// Resolve an Apple gain auxiliary whose root is an identity or a grid
    /// with derived inputs. The primary, optional alpha, and gain share
    /// resource limits and must have disjoint input graphs.
    pub fn derived_apple_gain_map(&self) -> Result<Option<DerivedAppleGainMap<'a>>> {
        let Some(id) = self.apple_gain_id()? else {
            return Ok(None);
        };
        if !self.is_nested_derived(id) {
            return Ok(None);
        }
        let headroom = self.gain_headroom(id)?;
        let image = self.derived_gain_graph(id, None)?;
        Ok(Some(DerivedAppleGainMap { image, headroom }))
    }

    /// Resolve the unique Apple HDR gain map attached to the primary image.
    /// Neither an unrelated XMP packet nor a bare ISO tmap item is an Apple map.
    /// Accepts uncompressed Apple camera XMP up to 64 KiB, with a finite
    /// headroom of 1–128. XMP v1 permits one linked primary Exif up to 1 MiB
    /// for MakerNote calibration. Unsupported layouts and ambiguous maps are errors.
    /// Use [Self::derived_apple_gain_map] for identities and nested grids.
    pub fn apple_gain_map(&self) -> Result<Option<AppleGainMap<'a>>> {
        let Some(id) = self.apple_gain_id()? else {
            return Ok(None);
        };
        let info = self.item(id).ok_or(Error::Missing("gain map"))?;
        let headroom = self.gain_headroom(id)?;
        let (image, orientation, crop_index) = match &info.kind {
            b"grid" => {
                let grid = self.resolve_grid(id)?;
                if &grid.tiles[0].kind != b"hvc1" {
                    return Err(Error::Unsupported("gain map tile codec"));
                }
                let orientation = grid.orientation.clone();
                let crop_index = grid.crop_index;
                (PrimaryImage::Grid(grid), orientation, crop_index)
            }
            b"hvc1" => {
                // The typed auxiliary lookup has already rejected nested
                // or dependent coded images. Preserve irot/imir separately.
                let mut extra = GridProperties::default();
                let mut item =
                    PrimaryItem::from_properties(self.meta, id, info.kind, Some(&mut extra))?;
                item.data = item_data(self.file, self.meta, id as usize, MAX_ITEM_BYTES)?;
                (
                    PrimaryImage::Coded(item),
                    extra.orientation,
                    extra.crop_index,
                )
            }
            _ => return Err(Error::Unsupported("gain map codec")),
        };
        Ok(Some(AppleGainMap {
            id,
            image,
            orientation,
            crop_index,
            headroom,
        }))
    }

    // Only follow cdsc links that describe this auxiliary. Use the MIME type
    // rather than searching image bytes or trusting a metadata item name.
    fn gain_headroom(&self, id: u32) -> Result<Option<f32>> {
        let mut linked = [false; MAX_ITEMS];
        for edge in self
            .references()
            .filter(|e| e.to == id && &e.kind == b"cdsc")
        {
            let pos = self
                .items()
                .binary_search_by_key(&edge.from, |item| item.id)
                .map_err(|_| Error::Invalid("gain metadata reference"))?;
            if std::mem::replace(&mut linked[pos], true) {
                return Err(Error::Invalid("duplicate gain metadata reference"));
            }
        }
        let mut xmp = None;
        visit_items(required(self.meta, b"iinf")?, |_, _, key, mut r| {
            let pos = self
                .items()
                .binary_search_by_key(&(key as u32), |item| item.id)
                .map_err(|_| Error::Missing("metadata item"))?;
            let item = self.items()[pos];
            if !linked[pos] || &item.kind != b"mime" {
                return Ok(());
            }
            r.take(6)?; // protection index and item type
            let mut fields = r.0.splitn(3, |&c| c == 0);
            fields.next(); // item name
            if fields.next() != Some(b"application/rdf+xml".as_slice()) {
                return Ok(());
            }
            if item.protected || !matches!(fields.next(), Some(b"" | b"\0")) {
                return Err(Error::Unsupported("gain map XMP encoding"));
            }
            if xmp.replace(key).is_some() {
                return Err(Error::Invalid("multiple gain map XMP packets"));
            }
            Ok(())
        })?;
        let Some(key) = xmp else { return Ok(None) };
        let data = item_data(self.file, self.meta, key, MAX_XMP)?;
        match parse_headroom(&data)? {
            Headroom::Direct(value) => Ok(value),
            Headroom::Legacy => self.apple_maker_headroom(),
        }
    }
}

// Recognise the small UTF-8 XMP subset written by Apple cameras. Consume
// paired elements in order and exact qualified names, never a substring
// inside another attribute, a comment, or an unrelated namespace. No DTD,
// processing instructions, namespace rebinding or entity expansion.
const BAD_XMP: Error = Error::Invalid("gain map XMP");
const VERSION: &str = "HDRGainMap:HDRGainMapVersion";
const HEADROOM: &str = "HDRGainMap:HDRGainMapHeadroom";

enum Headroom {
    Direct(Option<f32>),
    Legacy,
}

fn parse_headroom(data: &[u8]) -> Result<Headroom> {
    let mut s = std::str::from_utf8(data).map_err(|_| BAD_XMP)?;
    let mut version = None;
    let mut headroom = None;
    let mut property = |name: &str, text: &str| {
        let text = text.trim();
        match name {
            VERSION => {
                if version
                    .replace(text.parse::<u32>().map_err(|_| BAD_XMP)?)
                    .is_some()
                {
                    return Err(BAD_XMP);
                }
            }
            HEADROOM => {
                let h = text.parse::<f32>().map_err(|_| BAD_XMP)?;
                if !(1.0..=128.0).contains(&h) || headroom.replace(h).is_some() {
                    return Err(BAD_XMP);
                }
            }
            _ => return Err(Error::Unsupported("gain map XMP property")),
        }
        Ok(())
    };
    let mut short = false;
    for (tag, binding, uri, optional) in [
        ("<x:xmpmeta", "xmlns:x", "adobe:ns:meta/", "x:xmptk"),
        (
            "<rdf:RDF",
            "xmlns:rdf",
            "http://www.w3.org/1999/02/22-rdf-syntax-ns#",
            "",
        ),
        (
            "<rdf:Description",
            "xmlns:HDRGainMap",
            "http://ns.apple.com/HDRGainMap/1.0/",
            "rdf:about",
        ),
    ] {
        s = s.trim_start().strip_prefix(tag).ok_or(BAD_XMP)?;
        let description = tag == "<rdf:Description";
        let (mut bound, mut extra) = (false, false);
        loop {
            let rest = s.trim_start();
            if let Some(tail) = rest.strip_prefix('>') {
                s = tail;
                break;
            }
            if let Some(tail) = rest.strip_prefix("/>") {
                if !description {
                    return Err(BAD_XMP);
                }
                s = tail;
                short = true;
                break;
            }
            if rest.len() == s.len() {
                return Err(BAD_XMP);
            }
            let (attr, value) = rest.split_once('=').ok_or(BAD_XMP)?;
            let value = value.trim_start();
            let quote = value
                .chars()
                .next()
                .filter(|c| matches!(c, '\'' | '"'))
                .ok_or(BAD_XMP)?;
            let (value, tail) = value[1..].split_once(quote).ok_or(BAD_XMP)?;
            if value.contains(['<', '&', '\0']) {
                return Err(BAD_XMP);
            }
            match attr.trim_end() {
                a if a == binding && value == uri && !bound => bound = true,
                a if a == optional && !a.is_empty() && !extra => extra = true,
                a if description => property(a, value)?,
                _ => return Err(BAD_XMP),
            }
            s = tail;
        }
        if !bound {
            return Err(BAD_XMP);
        }
    }
    if !short {
        loop {
            s = s.trim_start();
            if let Some(tail) = s.strip_prefix("</rdf:Description>") {
                s = tail;
                break;
            }
            let (name, value) = s
                .strip_prefix('<')
                .and_then(|t| t.split_once('>'))
                .ok_or(BAD_XMP)?;
            let (value, close) = value.split_once('<').ok_or(BAD_XMP)?;
            property(name, value)?;
            s = close
                .strip_prefix('/')
                .and_then(|t| t.strip_prefix(name))
                .and_then(|t| t.strip_prefix('>'))
                .ok_or(BAD_XMP)?;
        }
    }
    let tail = s.trim_start().strip_prefix("</rdf:RDF>").ok_or(BAD_XMP)?;
    if tail.trim() != "</x:xmpmeta>" {
        return Err(BAD_XMP);
    }
    match version {
        Some(131072) => Ok(Headroom::Direct(headroom)),
        Some(65536) if headroom.is_none() => Ok(Headroom::Legacy),
        _ => Err(Error::Unsupported("Apple gain map version")),
    }
}
