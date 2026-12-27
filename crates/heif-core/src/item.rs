// SPDX-License-Identifier: LGPL-3.0-or-later
use crate::boxes::{Reader, Result};
use crate::{Boxes, FileType, ItemError as Error};
use std::borrow::Cow;

pub(crate) mod annotations;
mod derived;
mod diagnostics;
mod embedded;
mod gain;
mod grid;
mod hdr;
mod index;
mod iso;
mod overlay;
pub(crate) mod regions;
pub use derived::{DerivedImage, DerivedNode};
pub use diagnostics::{IsoGainMapDiagnostics, VividGainMapDiagnostics, VividLayout};
pub use embedded::OppoGainMap;
pub use gain::{AppleGainMap, DerivedAppleGainMap};
pub use grid::{Grid, Orientation, PrimaryImage, grid_crop};
pub use hdr::{
    ContentLightLevel, DecodedMasteringDisplayColourVolume, HdrMetadata,
    MasteringDisplayColourVolume,
};
pub use index::{HuaweiGainMap, ImageIndex, ItemInfo, ItemReference};
pub use iso::{IsoGainMap, IsoGainMapMetadata};
pub use overlay::{MAX_OVERLAY_LAYERS, OverlayImage, OverlayLayer};

pub(crate) const MAX_ITEMS: usize = 1000;
// The default libheif limit for ipco is max_children_per_box, while
// iinf uses max_items. Share the property limit with the collection writer.
pub(crate) const MAX_PROPERTIES: usize = 100;
const MAX_EXTENTS: usize = 32;
const MAX_ITEM_BYTES: usize = 256 << 20;
pub(crate) const MAX_DERIVED_DEPTH: usize = 32;
pub(crate) const MAX_DERIVED_TRANSFORMS: usize = 32;
pub(crate) const MAX_DERIVED_PIXELS: u64 = 142_606_336;
pub(crate) const MAX_DERIVED_WORK: u64 = 4 * MAX_DERIVED_PIXELS;

// libheif 1.23.7, HeifContext::interpret_heif_file. The type excludes the
// terminating NUL and any subsequent subtype data.
pub(crate) fn is_alpha_type(value: &[u8]) -> bool {
    matches!(
        value,
        b"urn:mpeg:avc:2015:auxid:1"
            | b"urn:mpeg:hevc:2015:auxid:1"
            | b"urn:mpeg:mpegB:cicp:systems:auxiliary:alpha"
    )
}

pub(crate) fn is_depth_type(value: &[u8]) -> bool {
    matches!(
        value,
        b"urn:mpeg:hevc:2015:auxid:2" | b"urn:mpeg:mpegB:cicp:systems:auxiliary:depth"
    )
}

/// Colour information associated with the primary item, if supplied.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Nclx {
    pub primaries: u16,
    pub transfer: u16,
    pub matrix: u16,
    pub full_range: bool,
}

/// The primary item or an image selected by [`ImageIndex::resolve`],
/// without decoding or applying transforms.
/// Contiguous file and idat ranges borrow the input. Disjoint ranges are
/// assembled once, in extent order. Auxiliary and transformed images are
/// explicitly identified so the decoder can decline unsupported layouts.
#[derive(Debug)]
pub struct PrimaryItem<'a> {
    pub id: u32,
    pub kind: [u8; 4],
    pub width: u32,
    pub height: u32,
    pub data: Cow<'a, [u8]>,
    pub av1_config: Option<&'a [u8]>,
    /// AV1 operating point selected by `a1op`. Absent selects point 0
    /// unless the caller explicitly requests a different point.
    /// The decoder verifies the index against the coded sequence.
    pub av1_operating_point: Option<u8>,
    /// Explicit AV1 spatial layer from `lsel`. Absent or 0xffff selects
    /// the highest spatial layer of the selected operating point.
    pub av1_spatial_layer: Option<u8>,
    /// Complete vvcC FullBox payload, including version and flags.
    pub vvc_config: Option<&'a [u8]>,
    /// AVC decoder configuration record associated with this item.
    pub avc_config: Option<&'a [u8]>,
    /// HEVC decoder configuration record associated with this item.
    pub hevc_config: Option<&'a [u8]>,
    /// For `jpeg`, the optional bitstream prefix in jpgC. For `j2k1`,
    /// the j2kH child boxes. Only jpgC may be prepended to coded bytes.
    pub jpeg_config: Option<&'a [u8]>,
    /// Component definitions of an uncompressed item.
    pub cmpd: Option<&'a [u8]>,
    /// Uncompressed frame configuration (uncC).
    pub unc_c: Option<&'a [u8]>,
    /// Generic compression and compressed unit directory for unci.
    pub cmp_c: Option<&'a [u8]>,
    pub icef: Option<&'a [u8]>,
    pub cpat: Option<&'a [u8]>,
    /// Unmodified clean aperture property, if present.
    pub clean_aperture: Option<&'a [u8]>,
    /// Rotation or mirroring requires additional handling in association order.
    pub has_orientation: bool,
    pub pixel_depths: Option<&'a [u8]>,
    pub color: Option<Nclx>,
    /// Horizontal and vertical spacing from the associated `pasp` property.
    /// Raw values are preserved, including zero. See [`Self::pixel_aspect_ratio_or_default`].
    pub pixel_aspect_ratio: Option<(u32, u32)>,
    /// Type string in the auxiliary image property, without the terminator
    /// or optional subtype bytes. Applies to this item, not its children.
    pub auxiliary_type: Option<&'a [u8]>,
    pub has_auxiliary: bool,
    pub has_transform: bool,
}

// Bound scans even for a file consisting entirely of empty boxes.
fn children(data: &[u8]) -> impl Iterator<Item = Result<crate::BoxView<'_>>> {
    Boxes::new(data)
        .enumerate()
        .map(|(i, b)| if i >= MAX_ITEMS { Err(Error::Limit) } else { b })
}

fn unique<'a>(data: &'a [u8], kind: &[u8; 4]) -> Result<Option<&'a [u8]>> {
    let mut found = None;
    for b in children(data) {
        let b = b?;
        if b.kind == *kind && found.replace(b.payload).is_some() {
            return Err(Error::Invalid("duplicate box"));
        }
    }
    Ok(found)
}

fn required<'a>(data: &'a [u8], kind: &[u8; 4]) -> Result<&'a [u8]> {
    unique(data, kind)?.ok_or(Error::Missing("required box"))
}

fn id_size(wide: bool) -> usize {
    if wide { 4 } else { 2 }
}

fn visit_items(
    data: &[u8],
    mut visit: impl FnMut(u8, usize, usize, Reader<'_>) -> Result<()>,
) -> Result<()> {
    let mut r = Reader(data);
    let (v, _) = r.full(1, 0)?;
    let count = r.uint(id_size(v == 1))?;
    if count > MAX_ITEMS {
        return Err(Error::Limit);
    }
    let mut seen = 0;
    for entry in children(r.0) {
        let entry = entry?;
        if &entry.kind != b"infe" {
            return Err(Error::Invalid("item info"));
        }
        seen += 1;
        let mut info = Reader(entry.payload);
        let (v, flags) = info.full(3, 1)?;
        let id = info.uint(id_size(v == 3))?;
        visit(v, flags, id, info)?;
    }
    if seen != count {
        return Err(Error::Invalid("item count"));
    }
    Ok(())
}

fn item_type(data: &[u8], id: usize) -> Result<[u8; 4]> {
    let mut kind = None;
    visit_items(data, |v, flags, current, mut info| {
        if current != id {
            return Ok(());
        }
        if v < 2 || flags != 0 || info.uint(2)? != 0 {
            return Err(Error::Unsupported(
                "legacy, hidden or protected primary item",
            ));
        }
        if kind.replace(info.fourcc()?).is_some() || !info.0.contains(&0) {
            return Err(Error::Invalid("primary item entry"));
        }
        Ok(())
    })?;
    kind.ok_or(Error::Missing("primary item entry"))
}

// A pymd grouping can use base to associate lower-resolution AV1
// pictures with the full-resolution member. These are independently
// coded images. Never follow the link as an additional bitstream.
fn pyramid_layer(meta: &[u8], id: usize, base: usize) -> Result<bool> {
    let Some(groups) = unique(meta, b"grpl")? else {
        return Ok(false);
    };
    let Some(payload) = unique(groups, b"pymd")? else {
        return Ok(false);
    };
    let mut r = Reader(payload);
    r.full(0, 0)?;
    let _group_id = r.uint(4)?;
    let count = r.uint(4)?;
    if !(2..=MAX_ITEMS).contains(&count) {
        return Err(Error::Invalid("pyramid layer count"));
    }
    let mut ids = Vec::new();
    ids.try_reserve_exact(count).map_err(|_| Error::Limit)?;
    for _ in 0..count {
        ids.push(r.uint(4)?);
    }
    if ids.last() != Some(&base) || !ids.contains(&id) {
        return Ok(false);
    }
    ids.sort_unstable();
    if ids[0] == 0 || ids.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(Error::Invalid("pyramid layer ID"));
    }
    // tile dimensions and six bytes per layer
    r.take(4 + 6 * count)?;
    r.end()?;
    Ok(&item_type(required(meta, b"iinf")?, base)? == b"av01")
}

fn auxiliary(data: &[u8], id: usize, meta: &[u8], kind: [u8; 4]) -> Result<bool> {
    let mut r = Reader(data);
    let (v, _) = r.full(1, 0)?;
    let n = id_size(v == 1);
    let mut aux = false;
    let mut pyramid = false;
    for reference in children(r.0) {
        let reference = reference?;
        let mut refs = Reader(reference.payload);
        let from = refs.uint(n)?;
        let count = refs.uint(2)?;
        if count > MAX_ITEMS {
            return Err(Error::Limit);
        }
        for _ in 0..count {
            let to = refs.uint(n)?;
            if from == to {
                return Err(Error::Invalid("self reference"));
            }
            if (&reference.kind == b"auxl" && to == id)
                || (&reference.kind == b"prem" && from == id)
            {
                aux = true;
            }
            if from == id && matches!(&reference.kind, b"dimg" | b"base") {
                if &reference.kind != b"base"
                    || &kind != b"av01"
                    || count != 1
                    || pyramid
                    || !pyramid_layer(meta, id, to)?
                {
                    return Err(Error::Unsupported("dependent primary item"));
                }
                pyramid = true;
            }
        }
        refs.end()?;
    }
    Ok(aux)
}

fn inside_mdat(file: &[u8], start: usize, end: usize) -> Result<bool> {
    for b in children(file) {
        let b = b?;
        if &b.kind == b"mdat"
            && start >= b.payload_offset
            && end <= b.payload_offset + b.payload.len()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn item_data<'a>(
    file: &'a [u8],
    meta: &'a [u8],
    id: usize,
    budget: usize,
) -> Result<Cow<'a, [u8]>> {
    read_item_data(file, meta, id, budget, false, false)
}

fn read_item_data<'a>(
    file: &'a [u8],
    meta: &'a [u8],
    id: usize,
    mut budget: usize,
    allow_empty: bool,
    identity: bool,
) -> Result<Cow<'a, [u8]>> {
    let mut result = None;
    visit_locations(meta, |item, location| {
        if item == id {
            if result.is_some() {
                return Err(Error::Invalid("primary location"));
            }
            // An explicit empty iloc (e.g. iden) is valid for a raw data
            // query. Normal image loads still require at least one extent.
            result = Some(if allow_empty && location.empty(file, identity)? {
                Cow::Borrowed(&file[..0])
            } else {
                location.load(file, meta, &mut budget)?
            });
        }
        Ok(())
    })?;
    result.ok_or(Error::Missing("primary item data"))
}

struct Location<'a> {
    method: usize,
    external: usize,
    base: &'a [u8],
    num: usize,
    index: usize,
    off: usize,
    len: usize,
    extents: &'a [u8],
}

fn visit_locations(
    meta: &[u8],
    mut visit: impl FnMut(usize, Location<'_>) -> Result<()>,
) -> Result<()> {
    let mut r = Reader(required(meta, b"iloc")?);
    let (v, _) = r.full(2, 0)?;
    let a = r.uint(1)?;
    let b = r.uint(1)?;
    let (off, len, base, index) = (a >> 4, a & 15, b >> 4, b & 15);
    if ![off, len, base, index]
        .iter()
        .all(|n| matches!(n, 0 | 4 | 8))
        || (v == 0 && index != 0)
    {
        return Err(Error::Invalid("iloc field sizes"));
    }
    let n = id_size(v == 2);
    let count = r.uint(n)?;
    if count > MAX_ITEMS {
        return Err(Error::Limit);
    }
    for _ in 0..count {
        let item = r.uint(n)?;
        let method = if v == 0 { 0 } else { r.uint(2)? };
        let external = r.uint(2)?;
        let base = r.take(base)?;
        let num = r.uint(2)?;
        if num > MAX_EXTENTS {
            return Err(Error::Limit);
        }
        let extents = r.take(num * (index + off + len))?;
        visit(
            item,
            Location {
                method,
                external,
                base,
                num,
                index,
                off,
                len,
                extents,
            },
        )?;
    }
    r.end()
}

impl Location<'_> {
    fn empty(&self, file: &[u8], identity: bool) -> Result<bool> {
        if self.external != 0 || self.method > 1 {
            return Ok(false);
        }
        if self.num == 0 {
            return Ok(true);
        }
        // add_item("iden", NULL, 0) in libheif 1.23.7 writes one explicit
        // zero-length extent at the end of mdat. Do not change the regular
        // rule that a zero length extends to EOF for coded images.
        if !identity || self.method != 0 || self.num != 1 || self.len == 0 {
            return Ok(false);
        }
        let mut r = Reader(self.extents);
        r.take(self.index)?;
        let start = Reader(self.base)
            .uint(self.base.len())?
            .checked_add(r.uint(self.off)?)
            .ok_or(Error::Limit)?;
        if r.uint(self.len)? != 0 || start != file.len() {
            return Ok(false);
        }
        inside_mdat(file, start, start)
    }

    fn load<'a>(
        &self,
        file: &'a [u8],
        meta: &'a [u8],
        budget: &mut usize,
    ) -> Result<Cow<'a, [u8]>> {
        let Self {
            method,
            external,
            base,
            num,
            index,
            off,
            len,
            extents,
        } = *self;
        let origin = Reader(base).uint(base.len())?;
        let mut r = Reader(extents);
        if num == 0 {
            return Err(Error::Invalid("primary location"));
        }
        if external != 0 {
            return Err(Error::Unsupported("external data reference"));
        }
        let source = match method {
            0 => file,
            1 => required(meta, b"idat")?,
            _ => return Err(Error::Unsupported("item construction method")),
        };
        let mut ranges = [(0, 0); MAX_EXTENTS];
        let mut total: usize = 0;
        let mut contiguous = true;
        for i in 0..num {
            r.take(index)?;
            let start = origin.checked_add(r.uint(off)?).ok_or(Error::Limit)?;
            let length = r.uint(len)?;
            let end = if length == 0 {
                source.len()
            } else {
                start.checked_add(length).ok_or(Error::Limit)?
            };
            if start >= end || end > source.len() {
                return Err(Error::Truncated);
            }
            if method == 0 && !inside_mdat(file, start, end)? {
                return Err(Error::Invalid("extent outside mdat"));
            }
            total = total.checked_add(end - start).ok_or(Error::Limit)?;
            if total > *budget {
                return Err(Error::Limit);
            }
            if i > 0 && start != ranges[i - 1].1 {
                contiguous = false;
            }
            ranges[i] = (start, end);
        }
        *budget -= total;
        Ok(if contiguous {
            Cow::Borrowed(&source[ranges[0].0..ranges[num - 1].1])
        } else {
            let mut data = Vec::new();
            data.try_reserve_exact(total).map_err(|_| Error::Limit)?;
            for &(start, end) in &ranges[..num] {
                data.extend_from_slice(&source[start..end]);
            }
            Cow::Owned(data)
        })
    }
}

fn picture_metadata(file: &[u8]) -> Result<&[u8]> {
    let mut m = Reader(required(file, b"meta")?);
    m.full(0, 0)?;
    let meta = m.0;
    let mut handler = Reader(required(meta, b"hdlr")?);
    handler.full(0, 0)?;
    handler.take(4)?;
    if &handler.fourcc()? != b"pict" {
        return Err(Error::Unsupported("metadata handler"));
    }
    Ok(meta)
}

fn metadata(file: &[u8]) -> Result<(&[u8], usize)> {
    FileType::parse(file).map_err(|_| Error::Invalid("file type"))?;
    let meta = picture_metadata(file)?;
    let mut pitm = Reader(required(meta, b"pitm")?);
    let (v, _) = pitm.full(1, 0)?;
    let id = pitm.uint(id_size(v == 1))?;
    pitm.end()?;
    if id == 0 {
        return Err(Error::Invalid("primary id"));
    }
    Ok((meta, id))
}

impl<'a> PrimaryItem<'a> {
    /// Borrow the coded image without applying its display transforms.
    /// A grid decoder uses this to process the aperture, rotation and
    /// mirroring in association order after decoding the stored planes.
    pub fn coded_view(&self) -> PrimaryItem<'_> {
        PrimaryItem {
            id: self.id,
            kind: self.kind,
            width: self.width,
            height: self.height,
            data: Cow::Borrowed(self.data.as_ref()),
            av1_config: self.av1_config,
            av1_operating_point: self.av1_operating_point,
            av1_spatial_layer: self.av1_spatial_layer,
            vvc_config: self.vvc_config,
            avc_config: self.avc_config,
            hevc_config: self.hevc_config,
            jpeg_config: self.jpeg_config,
            cmpd: self.cmpd,
            unc_c: self.unc_c,
            cmp_c: self.cmp_c,
            icef: self.icef,
            cpat: self.cpat,
            clean_aperture: None,
            has_orientation: false,
            pixel_depths: self.pixel_depths,
            color: self.color,
            pixel_aspect_ratio: self.pixel_aspect_ratio,
            auxiliary_type: self.auxiliary_type,
            has_auxiliary: self.has_auxiliary,
            has_transform: false,
        }
    }

    /// Return the signalled pixel spacing, or square pixels when `pasp`
    /// is absent. Check for zero before dividing either component.
    pub fn pixel_aspect_ratio_or_default(&self) -> (u32, u32) {
        self.pixel_aspect_ratio.unwrap_or((1, 1))
    }

    /// Resolve pitm, infe, iloc, iref and associated properties without
    /// walking dependency graphs or trusting file-supplied allocation sizes.
    pub fn parse(file: &'a [u8]) -> Result<Self> {
        let (meta, id) = metadata(file)?;
        let kind = item_type(required(meta, b"iinf")?, id)?;
        Self::resolve(file, meta, id, kind)
    }

    /// Resolve a standalone still stored in the picture metadata of an
    /// `avis` file without a designated primary. This does not select a
    /// primary, read a track or assume that this image is its first frame.
    ///
    /// Returns `None` for other brands and files with a `pitm`. This restricted
    /// reader requires exactly one visible, unprotected, independent AV1 item.
    pub fn avis_still(file: &'a [u8]) -> Result<Option<Self>> {
        let ty = FileType::parse(file).map_err(|_| Error::Invalid("file type"))?;
        if &ty.major_brand != b"avis" {
            return Ok(None);
        }
        let meta = picture_metadata(file)?;
        if unique(meta, b"pitm")?.is_some() {
            return Ok(None);
        }
        if unique(meta, b"iref")?.is_some() {
            return Err(Error::Unsupported("referenced sequence item"));
        }
        let mut id = None;
        let entries = required(meta, b"iinf")?;
        visit_items(entries, |_, _, candidate, _| {
            if candidate == 0 || id.replace(candidate).is_some() {
                return Err(Error::Invalid("standalone sequence item"));
            }
            Ok(())
        })?;
        let id = id.ok_or(Error::Missing("standalone sequence item"))?;
        let kind = item_type(entries, id)?;
        if &kind != b"av01" {
            return Err(Error::Unsupported("sequence item type"));
        }
        let item = Self::resolve(file, meta, id, kind)?;
        if item.has_transform || item.auxiliary_type.is_some() {
            return Err(Error::Unsupported("sequence item properties"));
        }
        Ok(Some(item))
    }

    fn resolve(file: &'a [u8], meta: &'a [u8], id: usize, kind: [u8; 4]) -> Result<Self> {
        let has_auxiliary = unique(meta, b"iref")?
            .map(|d| auxiliary(d, id, meta, kind))
            .transpose()?
            .unwrap_or(false);
        let mut item = Self::from_properties(meta, id as u32, kind, None)?;
        item.has_auxiliary = has_auxiliary;
        item.data = item_data(file, meta, id, MAX_ITEM_BYTES)?;
        Ok(item)
    }

    // An index can classify an attached image without walking the references
    // again or materialising its (possibly disjoint) coded extents.
    fn from_properties(
        meta: &'a [u8],
        id: u32,
        kind: [u8; 4],
        extra: Option<&mut grid::GridProperties<'a>>,
    ) -> Result<Self> {
        let item = Self::read_properties(meta, id, kind, extra)?;
        if item.width == 0 {
            return Err(Error::Missing("primary dimensions"));
        }
        Ok(item)
    }

    fn read_properties(
        meta: &'a [u8],
        id: u32,
        kind: [u8; 4],
        mut extra: Option<&mut grid::GridProperties<'a>>,
    ) -> Result<Self> {
        let mut item = Self::empty(id, kind);
        let mut seen = false;
        visit_associations(required(meta, b"iprp")?, |current, associations| {
            if current == id {
                if std::mem::replace(&mut seen, true) {
                    return Err(Error::Invalid("duplicate primary association"));
                }
                item.parse_properties(associations, extra.as_deref_mut())?;
            }
            Ok(())
        })?;
        Ok(item)
    }

    fn empty(id: u32, kind: [u8; 4]) -> Self {
        Self {
            id,
            kind,
            width: 0,
            height: 0,
            av1_config: None,
            av1_operating_point: None,
            av1_spatial_layer: None,
            vvc_config: None,
            avc_config: None,
            hevc_config: None,
            jpeg_config: None,
            cmpd: None,
            unc_c: None,
            cmp_c: None,
            icef: None,
            cpat: None,
            clean_aperture: None,
            has_orientation: false,
            pixel_depths: None,
            color: None,
            pixel_aspect_ratio: None,
            auxiliary_type: None,
            has_auxiliary: false,
            has_transform: false,
            data: Cow::Borrowed(&[]),
        }
    }
}

struct Associations<'a, 'b> {
    props: &'b [Option<crate::BoxView<'a>>],
    fields: &'a [u8],
    bytes: usize,
}

fn visit_associations<'a>(
    iprp: &'a [u8],
    mut visit: impl FnMut(u32, &Associations<'a, '_>) -> Result<()>,
) -> Result<()> {
    // Keep the usual property table on the stack. A caller admitting
    // more children can use long ipma indexes up to the bounded box scan.
    let mut inline = [None; MAX_PROPERTIES];
    let mut extended = Vec::new();
    for (i, prop) in children(required(iprp, b"ipco")?).enumerate() {
        let prop = prop?;
        if &prop.kind == b"j2kH" {
            crate::jpeg2000::validate_palettes(prop.payload)?;
        }
        if let Some(slot) = inline.get_mut(i) {
            *slot = Some(prop);
        } else {
            if extended.is_empty() {
                extended.try_reserve(MAX_ITEMS).map_err(|_| Error::Limit)?;
                extended.extend_from_slice(&inline);
            }
            extended.push(Some(prop));
        }
    }
    let props: &[_] = if extended.is_empty() {
        &inline
    } else {
        &extended
    };
    // A valid item has at most one association entry across all ipma
    // boxes. Bound the whole table, including when classifying auxiliaries.
    let mut remaining = MAX_ITEMS;
    for b in children(iprp) {
        let b = b?;
        if &b.kind != b"ipma" {
            continue;
        }
        let mut r = Reader(b.payload);
        let (v, flags) = r.full(1, 1)?;
        let entries = r.uint(4)?;
        remaining = remaining.checked_sub(entries).ok_or(Error::Limit)?;
        let bytes = 1 + flags;
        for _ in 0..entries {
            let id = r.uint(id_size(v == 1))? as u32;
            let num = r.uint(1)?;
            visit(
                id,
                &Associations {
                    props,
                    fields: r.take(num * bytes)?,
                    bytes,
                },
            )?;
        }
        r.end()?;
    }
    Ok(())
}

impl<'a> Associations<'a, '_> {
    // Check indexes and duplicates for every accessor, including lookups
    // that only need a subset of properties and never read image data.
    fn for_each(&self, visit: impl FnMut(crate::BoxView<'a>, bool) -> Result<()>) -> Result<()> {
        self.visit(visit, false)
    }

    fn visit(
        &self,
        mut visit: impl FnMut(crate::BoxView<'a>, bool) -> Result<()>,
        directory: bool,
    ) -> Result<()> {
        let mut seen = [0u64; MAX_ITEMS.div_ceil(64)];
        let mut fields = Reader(self.fields);
        let mask = 1 << (self.bytes * 8 - 1);
        while !fields.0.is_empty() {
            let field = fields.uint(self.bytes)?;
            if field == 0 {
                continue;
            }
            let essential = field & mask != 0;
            let index = (field & (mask - 1))
                .checked_sub(1)
                .ok_or(Error::Invalid("property index"))?;
            let p = self
                .props
                .get(index)
                .and_then(|v| *v)
                .ok_or(Error::Invalid("property index"))?;
            let bit = 1u64 << (index % 64);
            if seen[index / 64] & bit != 0 {
                if directory && matches!(&p.kind, b"imir" | b"irot" | b"clap") {
                    continue;
                }
                return Err(Error::Invalid("property index"));
            }
            seen[index / 64] |= bit;
            visit(p, essential)?;
        }
        Ok(())
    }
}

impl<'a> PrimaryItem<'a> {
    fn properties(
        &mut self,
        associations: &Associations<'a, '_>,
        grid: Option<&mut grid::GridProperties<'a>>,
    ) -> Result<()> {
        self.parse_properties(associations, grid)?;
        if self.width == 0 {
            return Err(Error::Missing("primary dimensions"));
        }
        Ok(())
    }

    // Only auxiliary classification may inspect an item without ispe.
    // All normal item, grid and tone-map resolution requires dimensions.
    fn parse_properties(
        &mut self,
        associations: &Associations<'a, '_>,
        mut grid: Option<&mut grid::GridProperties<'a>>,
    ) -> Result<()> {
        if self.width != 0 {
            return Err(Error::Invalid("duplicate primary association"));
        }
        // libheif appends display properties when a handle setter is called
        // with a new value. Pixel decoding can use the first optional value
        // while still validating every payload and rejecting essential conflicts.
        let mut essential_spacing = false;
        let mut essential_light = false;
        let mut essential_mastering = false;
        let mut hdr = HdrMetadata::default();
        let mut layer_selector = false;
        let mut projection_seen = false;
        let mut extended_pixi = None;
        associations.for_each(|p, essential| {
            if let Some(props) = grid.as_deref_mut() {
                if props.read(p)? {
                    return Ok(());
                }
            }
            let mut r = Reader(p.payload);
            match &p.kind {
                b"ispe" => {
                    r.full(0, 0)?;
                    if self.width != 0 {
                        return Err(Error::Invalid("duplicate dimensions"));
                    }
                    self.width = r.uint(4)? as u32;
                    self.height = r.uint(4)? as u32;
                    r.end()?;
                    if self.width == 0 || self.height == 0 {
                        return Err(Error::Invalid("dimensions"));
                    }
                }
                b"av1C" => {
                    if self.av1_config.replace(p.payload).is_some() {
                        return Err(Error::Invalid("duplicate av1C"));
                    }
                }
                // The AV1 OBU extension has a two-bit spatial_id. Leave
                // layer selection to the decoder, including checking that
                // any explicit request matches the returned picture.
                b"lsel" if &self.kind == b"av01" => {
                    if std::mem::replace(&mut layer_selector, true) {
                        return Err(Error::Invalid("duplicate lsel"));
                    }
                    let layer = r.uint(2)?;
                    r.end()?;
                    self.av1_spatial_layer = match layer {
                        0xffff => None,
                        0..=3 => Some(layer as u8),
                        _ => return Err(Error::Unsupported("AV1 spatial layer")),
                    };
                }
                b"a1op" if &self.kind == b"av01" => {
                    if self.av1_operating_point.is_some() {
                        return Err(Error::Invalid("duplicate a1op"));
                    }
                    let op = r.uint(1)?;
                    r.end()?;
                    // AV1 signals operating_points_cnt_minus_1 in five bits.
                    if op > 31 {
                        return Err(Error::Unsupported("AV1 operating point"));
                    }
                    self.av1_operating_point = Some(op as u8);
                }
                b"cmpd" | b"uncC" | b"cmpC" | b"icef" | b"cpat" if &self.kind == b"unci" => {
                    let slot = match &p.kind {
                        b"cmpd" => &mut self.cmpd,
                        b"uncC" => &mut self.unc_c,
                        b"cmpC" => &mut self.cmp_c,
                        b"cpat" => &mut self.cpat,
                        _ => &mut self.icef,
                    };
                    if slot.replace(p.payload).is_some() {
                        return Err(Error::Invalid("duplicate uncompressed property"));
                    }
                }
                b"j2kH" if &self.kind == b"j2k1" => {
                    if p.payload.is_empty() || self.jpeg_config.replace(p.payload).is_some() {
                        return Err(Error::Invalid("empty or duplicate j2kH"));
                    }
                }
                b"jpgC" if &self.kind == b"jpeg" => {
                    if p.payload.is_empty() || self.jpeg_config.replace(p.payload).is_some() {
                        return Err(Error::Invalid("empty or duplicate jpgC"));
                    }
                }
                b"vvcC" if &self.kind == b"vvc1" => {
                    if p.payload.is_empty() || self.vvc_config.replace(p.payload).is_some() {
                        return Err(Error::Invalid("empty or duplicate vvcC"));
                    }
                }
                b"avcC" if &self.kind == b"avc1" => {
                    if p.payload.is_empty() || self.avc_config.replace(p.payload).is_some() {
                        return Err(Error::Invalid("empty or duplicate avcC"));
                    }
                }
                b"hvcC" => {
                    if self.hevc_config.replace(p.payload).is_some() {
                        return Err(Error::Invalid("duplicate hvcC"));
                    }
                }
                b"pixi" => {
                    let (_, flags) = r.full(0, usize::from(&self.kind == b"av01"))?;
                    let channels = r.uint(1)?;
                    if self.pixel_depths.replace(r.take(channels)?).is_some() {
                        return Err(Error::Invalid("duplicate pixi"));
                    }
                    if flags == 1 {
                        // av1C can occur after pixi in the association list.
                        extended_pixi = Some((r, channels));
                    } else {
                        r.end()?;
                    }
                }
                b"mskC" if &self.kind == b"mski" => {
                    r.full(0, 0)?;
                    if !matches!(r.uint(1)?, 8 | 16) {
                        return Err(Error::Unsupported("mski depth"));
                    }
                    r.end()?;
                }
                b"auxC" => {
                    r.full(0, 0)?;
                    let end =
                        r.0.iter()
                            .position(|&c| c == 0)
                            .ok_or(Error::Invalid("auxiliary type"))?;
                    if end == 0 || self.auxiliary_type.replace(&r.0[..end]).is_some() {
                        return Err(Error::Invalid("auxiliary type"));
                    }
                }
                b"pasp" => {
                    let spacing = (r.uint(4)? as u32, r.uint(4)? as u32);
                    r.end()?;
                    if self.pixel_aspect_ratio.is_some() && (essential || essential_spacing) {
                        return Err(Error::Invalid("duplicate pasp"));
                    }
                    essential_spacing = essential;
                    self.pixel_aspect_ratio.get_or_insert(spacing);
                }
                b"colr" => {
                    if &r.fourcc()? != b"nclx" {
                        if essential {
                            return Err(Error::Unsupported("essential color profile"));
                        }
                        return Ok(());
                    }
                    let color = Nclx {
                        primaries: r.uint(2)? as u16,
                        transfer: r.uint(2)? as u16,
                        matrix: r.uint(2)? as u16,
                        full_range: r.uint(1)? & 128 != 0,
                    };
                    r.end()?;
                    if self.color.replace(color).is_some() {
                        return Err(Error::Invalid("duplicate nclx"));
                    }
                }
                // Static display metadata may accompany either rendition.
                // Its luminance values never replace ISO gain-map fractions.
                b"clli" | b"mdcv" => {
                    let (seen, required) = if &p.kind == b"clli" {
                        (hdr.content_light_level.is_some(), &mut essential_light)
                    } else {
                        (
                            hdr.mastering_display_colour_volume.is_some(),
                            &mut essential_mastering,
                        )
                    };
                    if seen && !essential && !*required {
                        HdrMetadata::default().read(p)?;
                    } else {
                        hdr.read(p)?;
                        *required = essential;
                    }
                }
                b"clap" => {
                    if self.clean_aperture.replace(p.payload).is_some() {
                        return Err(Error::Invalid("duplicate clap"));
                    }
                    self.has_transform = true;
                }
                b"irot" | b"imir" => {
                    self.has_orientation = true;
                    self.has_transform = true;
                }
                // libheif can mark prfr essential when set on a handle.
                // Return the projected raster and expose its format via ImageIndex.
                b"prfr" => {
                    if std::mem::replace(&mut projection_seen, true) {
                        return Err(Error::Invalid("duplicate projection"));
                    }
                    if matches!(
                        annotations::OmafProjection::parse(p.payload)?,
                        annotations::OmafProjection::Reserved(_)
                    ) && essential
                    {
                        return Err(Error::Unsupported("essential projection"));
                    }
                }
                _ if essential => return Err(Error::Unsupported("essential property")),
                _ => {}
            }
            Ok(())
        })?;
        if let Some((r, channels)) = extended_pixi {
            self.check_av1_channels(r, channels)?;
        }
        Ok(())
    }

    // Extended pixi (ISO/IEC 23008-12:2024/CDAM 2:2025, 6.5.6.3).
    // AV1 supports one or three unsigned integer colour channels. The
    // codec adapter also checks their depths against the actual picture.
    fn check_av1_channels(&self, mut r: Reader<'_>, channels: usize) -> Result<()> {
        let Some([0x81, profile, layout, _, ..]) = self.av1_config else {
            return Err(Error::Invalid("av1C for extended pixi"));
        };
        let expected_channels = if layout & 0x10 != 0 { 1 } else { 3 };
        if channels != expected_channels {
            return Err(Error::Invalid("pixi channel count"));
        }
        for i in 0..channels {
            let flags = r.uint(1)?;
            if flags & !3 != 0 {
                return Err(Error::Unsupported("pixi channel format"));
            }
            if flags & 2 != 0 {
                let sampling = r.uint(1)?;
                let location = sampling & 15;
                let expected = if i == 0 {
                    0 // Luma is always full resolution.
                } else if profile >> 5 == 2 && layout & 0x20 == 0 {
                    1 // AV1 Professional colour below 12 bits is 4:2:2.
                } else {
                    match layout & 12 {
                        0 => 0,  // 4:4:4
                        8 => 1,  // 4:2:2
                        12 => 2, // 4:2:0
                        _ => return Err(Error::Invalid("av1C sampling")),
                    }
                };
                if sampling >> 4 != expected || location > 4 {
                    return Err(Error::Invalid("pixi sampling"));
                }
                // In 4:2:0 the AV1 chroma position can be unspecified,
                // vertical (location 0), or co-located (location 2).
                if expected == 2 && !matches!((layout & 3, location), (0, _) | (1, 0) | (2, 2)) {
                    return Err(Error::Invalid("pixi chroma position"));
                }
            }
            if flags & 1 != 0 {
                let end = r.0.iter().position(|&b| b == 0).ok_or(Error::Truncated)?;
                std::str::from_utf8(r.take(end + 1)?)
                    .map_err(|_| Error::Invalid("pixi channel label"))?;
            }
        }
        r.end()
    }
}
