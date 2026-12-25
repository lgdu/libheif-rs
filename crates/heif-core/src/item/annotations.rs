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

impl ImageIndex<'_> {
    fn annotations(&self, id: u32, mut f: impl FnMut(BoxView<'_>) -> Result<()>) -> Result<()> {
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
            if value.is_empty() || (!info.0.is_empty() && !string(&mut info)?.is_empty()) {
                return Err(Error::Unsupported("text MIME type or encoding"));
            }
            info.end()?;
            once(&mut mime, value.to_owned())
        })?;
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
        let data = item_data(self.file, self.meta, id as usize, MAX_ITEM_BYTES)?;
        Ok(TextItem {
            content_type: mime.ok_or(Error::Missing("text item"))?,
            text: utf8(&data)?.to_owned(),
            language,
        })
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
