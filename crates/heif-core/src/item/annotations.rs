// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{
    Error, ImageIndex, MAX_ITEM_BYTES, Reader, Result, item_data, required, unique,
    visit_associations, visit_items,
};
use crate::{
    BoxView, TaiClockInfo, TaiTimestamp,
    annotations::{string, terminated, utf8},
};

const CONTENT: [u8; 16] = 0x261ef3741d975bbaacbd9d2c8ea73522u128.to_be_bytes();
const COMPONENTS: [u8; 16] = 0x9db9dd6e373c5a4e811021fc83a911fdu128.to_be_bytes();
pub(crate) const TRACK_URI: &str = "urn:uuid:15beb8e4-944d-5fc6-a3dd-cb5a7e655c73";
const MAX_COMPONENTS: usize = 256;
pub(super) type Properties = Vec<([u8; 4], Vec<u8>)>;

/// UTF-8 MIME item linked by a text reference. Language is the optional elng tag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextItem {
    pub content_type: String,
    pub text: String,
    pub language: Option<String>,
}

/// OMAF projection signalling only. Flat is represented by absence of prfr.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum OmafProjection {
    #[default]
    Flat,
    Equirectangular,
    Cubemap,
    Reserved(u8),
}

impl OmafProjection {
    /// Read the FullBox payload and render the associated projection.
    pub fn dump_box(payload: &[u8]) -> Result<String> {
        let projection = match Self::parse(payload)? {
            Self::Equirectangular => "equirectangular",
            Self::Cubemap => "cube-map",
            _ => "reserved",
        };
        Ok(format!(
            "Box: prfr ----- (Projection Format)\nsize: 13   (header size: 12)\nprojection_type: {projection}\n"
        ))
    }
    pub(super) fn parse(payload: &[u8]) -> Result<Self> {
        let mut r = Reader(payload);
        r.full(0, 0)?;
        let value = match r.uint(1)? as u8 & 31 {
            0 => Self::Equirectangular,
            1 => Self::Cubemap,
            n => Self::Reserved(n),
        };
        r.end()?;
        Ok(value)
    }
}

/// Image properties. Empty component strings preserve unassigned positions.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ItemMetadata {
    pub clock: Option<TaiClockInfo>,
    pub timestamp: Option<TaiTimestamp>,
    pub content_id: Option<String>,
    pub component_ids: Vec<String>,
    pub projection: OmafProjection,
}

pub(super) fn managed(b: BoxView<'_>) -> bool {
    match &b.kind {
        b"taic" | b"itai" | b"prfr" => true,
        b"uuid" => b.payload.starts_with(&CONTENT) || b.payload.starts_with(&COMPONENTS),
        _ => false,
    }
}

impl ItemMetadata {
    pub(super) fn encode(&self) -> Result<Properties> {
        let mut p = Vec::new();
        if let Some(c) = self.clock {
            p.push((*b"taic", c.encode()?));
        }
        if let Some(t) = self.timestamp {
            let mut data = vec![0; 4];
            data.extend(t.to_packet());
            p.push((*b"itai", data));
        }
        if let Some(id) = &self.content_id {
            if id.len() > MAX_ITEM_BYTES {
                return Err(Error::Limit);
            }
            let mut data = CONTENT.to_vec();
            data.extend(utf8(id.as_bytes())?.as_bytes());
            p.push((*b"uuid", data));
        }
        if !self.component_ids.is_empty() {
            if self.component_ids.len() > MAX_COMPONENTS {
                return Err(Error::Limit);
            }
            let mut data = COMPONENTS.to_vec();
            data.extend((self.component_ids.len() as u32).to_be_bytes());
            for id in &self.component_ids {
                if id.len() >= MAX_ITEM_BYTES - data.len() {
                    return Err(Error::Limit);
                }
                data.extend(terminated(id)?);
            }
            p.push((*b"uuid", data));
        }
        let projection = match self.projection {
            OmafProjection::Flat => return Ok(p),
            OmafProjection::Equirectangular => 0,
            OmafProjection::Cubemap => 1,
            OmafProjection::Reserved(n @ 2..=31) => n,
            _ => return Err(Error::Invalid("projection")),
        };
        p.push((*b"prfr", vec![0, 0, 0, 0, projection]));
        Ok(p)
    }
}

fn once<T>(slot: &mut Option<T>, value: T) -> Result<()> {
    if slot.replace(value).is_some() {
        return Err(Error::Invalid("duplicate annotation"));
    }
    Ok(())
}

impl<'a> ImageIndex<'a> {
    /// Property indices in the C interface are local to an item's associations.
    #[doc(hidden)]
    pub fn associated_properties(&self, id: u32) -> Result<Vec<BoxView<'a>>> {
        let mut items = Vec::new();
        self.annotations(id, |b| {
            items.push(b);
            Ok(())
        })?;
        Ok(items)
    }

    fn annotations(&self, id: u32, mut f: impl FnMut(BoxView<'a>) -> Result<()>) -> Result<()> {
        if let Some(iprp) = unique(self.meta, b"iprp")? {
            let mut found = false;
            visit_associations(iprp, |current, a| {
                if current == id {
                    if found {
                        return Err(Error::Invalid("duplicate association"));
                    }
                    found = true;
                    a.for_each(|b, _| f(b))?;
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    pub fn item_metadata(&self, id: u32) -> Result<ItemMetadata> {
        self.item(id)
            .filter(|i| i.is_image)
            .ok_or(Error::Missing("image"))?;
        let mut meta = ItemMetadata::default();
        let mut components = None;
        let mut projection = None;
        self.annotations(id, |b| {
            if !managed(b) {
                return Ok(());
            }
            if b.payload.len() > MAX_ITEM_BYTES {
                return Err(Error::Limit);
            }
            let mut r = Reader(b.payload);
            match &b.kind {
                b"taic" => once(&mut meta.clock, TaiClockInfo::parse(b.payload)?),
                b"itai" => {
                    r.full(0, 0)?;
                    once(&mut meta.timestamp, TaiTimestamp::from_packet(r.0)?)
                }
                b"prfr" => once(&mut projection, OmafProjection::parse(b.payload)?),
                _ => {
                    if r.take(16)? == CONTENT {
                        return once(&mut meta.content_id, utf8(r.0)?.to_owned());
                    }
                    let count = r.uint(4)?;
                    if count > MAX_COMPONENTS {
                        return Err(Error::Limit);
                    }
                    let mut ids = Vec::new();
                    for _ in 0..count {
                        ids.push(string(&mut r)?.to_owned());
                    }
                    r.end()?;
                    once(&mut components, ids)
                }
            }
        })?;
        meta.projection = projection.unwrap_or_default();
        meta.component_ids = components.unwrap_or_default();
        Ok(meta)
    }

    pub fn text_item_ids(&self, image_id: u32) -> impl Iterator<Item = u32> + '_ {
        self.references()
            .filter(move |e| {
                e.to == image_id
                    && &e.kind == b"text"
                    && self.item(e.from).is_some_and(|i| &i.kind == b"mime")
            })
            .map(|e| e.from)
    }

    pub fn text_item(&self, id: u32) -> Result<TextItem> {
        self.text_item_with_limit(id, MAX_ITEM_BYTES)
    }

    /// Bound expanded content in bytes. MIME encoding is read from infe.
    pub fn text_item_with_limit(&self, id: u32, limit: usize) -> Result<TextItem> {
        let (content_type, encoding) = self.text_header(id)?;
        let data = item_data(self.file, self.meta, id as usize, MAX_ITEM_BYTES)?;
        let expanded;
        let bytes = if encoding == crate::TextCompression::None {
            if data.len() > limit {
                return Err(Error::Limit);
            }
            data.as_ref()
        } else {
            expanded = encoding.unpack(&data, limit.min(MAX_ITEM_BYTES))?;
            &expanded
        };
        let mut language = None;
        self.annotations(id, |b| {
            if &b.kind == b"elng" {
                let mut r = Reader(b.payload);
                r.full(0, 0)?;
                once(&mut language, string(&mut r)?.to_owned())?;
                r.end()?;
            }
            Ok(())
        })?;
        Ok(TextItem {
            content_type,
            text: utf8(bytes)?.to_owned(),
            language,
        })
    }

    /// Inspect a caption without inflating it.
    pub fn text_compression(&self, id: u32) -> Result<crate::TextCompression> {
        Ok(self.text_header(id)?.1)
    }

    fn text_header(&self, id: u32) -> Result<(String, crate::TextCompression)> {
        if !self.references().any(|e| {
            e.from == id && &e.kind == b"text" && self.item(e.to).is_some_and(|i| i.is_image)
        }) {
            return Err(Error::Missing("text reference"));
        }
        let mut mime = None;
        visit_items(required(self.meta, b"iinf")?, |_, _, current, mut info| {
            if current != id as usize {
                return Ok(());
            }
            if info.uint(2)? != 0 || &info.fourcc()? != b"mime" {
                return Err(Error::Unsupported("text item"));
            }
            string(&mut info)?;
            let value = string(&mut info)?;
            if value.is_empty() {
                return Err(Error::Unsupported("text MIME type or encoding"));
            }
            let encoding = if info.0.is_empty() {
                ""
            } else {
                string(&mut info)?
            };
            info.end()?;
            once(
                &mut mime,
                (value.to_owned(), crate::TextCompression::parse(encoding)?),
            )
        })?;
        mime.ok_or(Error::Missing("text item"))
    }
}

pub(crate) fn track_id(file: &[u8], payload: &[u8]) -> Result<Option<String>> {
    let mut meta = Reader(payload);
    meta.full(0, 0)?;
    let Some(iinf) = unique(meta.0, b"iinf")? else {
        return Ok(None);
    };
    let mut selected = None;
    visit_items(iinf, |v, _, id, mut info| {
        let protection = info.uint(2)?;
        if v >= 2 && &info.fourcc()? == b"uri " {
            string(&mut info)?;
            if string(&mut info)? == TRACK_URI {
                if protection != 0 {
                    return Err(Error::Unsupported("protected track ID"));
                }
                once(&mut selected, id)?;
            }
        }
        Ok(())
    })?;
    let Some(id) = selected else { return Ok(None) };
    let data = item_data(file, meta.0, id, MAX_ITEM_BYTES)?;
    let mut r = Reader(&data);
    let value = string(&mut r)?.to_owned();
    r.end()?;
    Ok(Some(value))
}

// Preserve the non-GIMI entries of a track-level meta box (notably Exif
// and XMP aliasing the still's mdat). Move them into this track's own idat
// so no absolute offsets survive a subsequent edit.
pub(crate) fn repack_track(
    file: &[u8],
    payload: &[u8],
    content: Option<&str>,
    w: &mut crate::writer::Writer,
) -> Result<()> {
    use crate::writer::Writer;
    use std::collections::BTreeMap;
    let mut meta = Reader(payload);
    meta.full(0, 0)?;
    let meta = meta.0;
    for child in super::children(meta) {
        if !matches!(
            &child?.kind,
            b"hdlr" | b"iinf" | b"iloc" | b"idat" | b"free"
        ) {
            return Err(Error::Unsupported("unmanaged track metadata"));
        }
    }
    let mut packets = BTreeMap::new();
    let mut budget = MAX_ITEM_BYTES;
    super::visit_locations(meta, |id, location| {
        let data = location.load(file, meta, &mut budget)?;
        if packets.insert(id, data).is_some() {
            return Err(Error::Invalid("track metadata location"));
        }
        Ok(())
    })?;
    let mut info = Writer(Vec::new());
    let mut target = None;
    let mut max_id = 0;
    let mut entries = Vec::new();
    let iinf = required(meta, b"iinf")?;
    visit_items(iinf, |version, flags, id, mut entry| {
        let id16 = u16::try_from(id).map_err(|_| Error::Limit)?;
        if version < 2 || id == 0 || entry.uint(2)? != 0 {
            return Err(Error::Unsupported("track metadata item"));
        }
        let kind = entry.fourcc()?;
        let bytes = packets
            .remove(&id)
            .ok_or(Error::Missing("track metadata packet"))?;
        max_id = max_id.max(id16);
        let mut clone = Reader(entry.0);
        string(&mut clone)?;
        if &kind == b"uri " && string(&mut clone)? == TRACK_URI {
            once(&mut target, id16)?;
        } else {
            let at = info.start(b"infe");
            info.u32((2 << 24) | flags as u32);
            info.u16(id16);
            info.u16(0);
            info.0.extend(kind);
            info.0.extend_from_slice(entry.0);
            info.end(at);
            entries.push((id16, bytes));
        }
        Ok(())
    })?;
    if !packets.is_empty() {
        return Err(Error::Invalid("orphan track packet"));
    }
    if let Some(value) = content {
        if value.len() >= MAX_ITEM_BYTES || entries.len() >= super::MAX_ITEMS {
            return Err(Error::Limit);
        }
        let id = target
            .or_else(|| max_id.checked_add(1))
            .ok_or(Error::Limit)?;
        let pos = info.start(b"infe");
        info.u32(2 << 24);
        info.u16(id);
        info.u16(0);
        info.0.extend(b"uri \0");
        info.0.extend(terminated(TRACK_URI)?);
        info.end(pos);
        entries.push((id, std::borrow::Cow::Owned(terminated(value)?)));
    }
    if entries.is_empty() {
        return Ok(());
    }
    let pos = w.start(b"meta");
    w.u32(0);
    w.leaf(b"hdlr", required(meta, b"hdlr")?);
    let ii = w.start(b"iinf");
    w.u32(0);
    w.u16(entries.len() as u16);
    w.0.extend(info.0);
    w.end(ii);
    let iloc = w.start(b"iloc");
    w.u32(1 << 24);
    w.u16(0x4400);
    w.u16(entries.len() as u16);
    let mut offset = 0usize;
    for (id, bytes) in &entries {
        w.u16(*id);
        w.u16(1);
        w.u16(0);
        w.u16(1);
        w.u32(offset as u32);
        w.u32(bytes.len() as u32);
        offset += bytes.len();
        if offset > MAX_ITEM_BYTES {
            return Err(Error::Limit);
        }
    }
    w.end(iloc);
    let idat = w.start(b"idat");
    for (_, bytes) in entries {
        w.0.extend_from_slice(&bytes);
    }
    w.end(idat);
    w.end(pos);
    Ok(())
}

#[test]
fn upstream_omaf_cubemap() {
    let file = b"\0\0\0\x0dprfr\0\0\0\0\x01";
    let b = crate::Boxes::new(file).next().unwrap().unwrap();
    assert_eq!(&b.kind, b"prfr");
    let projection = OmafProjection::parse(b.payload).unwrap();
    assert_eq!(projection, OmafProjection::Cubemap);
    assert_eq!(
        OmafProjection::dump_box(b.payload).unwrap(),
        "Box: prfr ----- (Projection Format)\nsize: 13   (header size: 12)\nprojection_type: cube-map\n"
    );
    let props = ItemMetadata {
        projection,
        ..Default::default()
    }
    .encode()
    .unwrap();
    assert_eq!(props.len(), 1);
    let mut out = crate::writer::Writer(Vec::new());
    out.leaf(&props[0].0, &props[0].1);
    assert_eq!(out.0, file);
}
