// SPDX-License-Identifier: LGPL-3.0-or-later
//! Sparse additions to an image collection. IDs here include metadata, while
//! the codec's image slots are dense. Resolve the mapping only at serialization.
use super::{Invalid, Limit, MAX_BYTES, Reference, Result};
use crate::item::{MAX_ITEMS, MAX_PROPERTIES};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

#[derive(Clone)]
pub(super) struct Metadata {
    pub kind: [u8; 4],
    pub fields: Arc<[u8]>,
    pub data: Arc<[u8]>,
}

#[derive(Clone)]
pub(super) struct Group {
    pub through: u16,
    pub kind: [u8; 4],
    pub from: u16,
    pub to: Arc<[u16]>,
}

#[derive(Clone)]
pub(super) struct Property {
    pub through: u16,
    pub id: u16,
    pub kind: [u8; 4],
    pub payload: Arc<[u8]>,
    pub essential: bool,
}

#[derive(Default, Clone)]
#[doc(hidden)]
pub struct StillEdits {
    pub(super) file_type: Option<Vec<u8>>,
    // In a unif file tracks occupy IDs, never infe or iloc records.
    pub(super) tracks: BTreeSet<u16>,
    pub(super) property_limit: Option<usize>,
    // A derived canvas occupies a file ID but never consumes a codec slot.
    pub(super) canvases: BTreeSet<u16>,
    pub(super) hidden: BTreeSet<u16>,
    pub(super) primary: Option<u16>,
    pub(super) tone: Option<(u16, u16, u16)>,
    pub(super) items: BTreeMap<u16, Metadata>,
    pub(super) names: BTreeMap<u16, Arc<[u8]>>,
    pub(super) properties: Vec<Property>,
    pub(super) refs: Vec<Group>,
    pub(super) pyramids: Vec<crate::Pyramid>,
}

fn id(value: u32) -> Result<u16> {
    if value == 0 || value as usize > MAX_ITEMS {
        return Err(Invalid("item id"));
    }
    Ok(value as u16)
}

impl StillEdits {
    // Apply a caller-selected ftyp while computing iloc, before media is
    // written. Replacing the prefix afterwards would invalidate offsets.
    pub fn set_file_type(&mut self, ty: crate::FileType<'_>) -> Result<()> {
        let mut bytes = Vec::new();
        ty.write_to(&mut bytes).map_err(|_| Limit)?;
        self.file_type = Some(bytes);
        Ok(())
    }

    pub(super) fn brands<'a>(&self, coded: &'a [u8]) -> &'a [u8] {
        // Full-grid and overlay writers allocate the canvas after the
        // inputs. The incremental writer derives its brand from the tiles.
        if self.refs.iter().any(|g| {
            &g.kind == b"dimg"
                && self.items.get(&g.from).is_some_and(|i| &i.kind == b"iovl")
                && g.to
                    .iter()
                    .any(|id| self.items.get(id).is_some_and(|i| &i.kind == b"iovl"))
        }) {
            // MIAF forbids an overlay directly inside another overlay.
            return b"mif1\0\0\0\0mif1";
        }
        if self.primary.is_some_and(|id| {
            self.refs
                .iter()
                .any(|g| g.from == id && &g.kind == b"dimg" && g.to.iter().all(|&i| i < id))
        }) {
            return b"mif1\0\0\0\0mif1miaf";
        }
        coded
    }

    pub fn is_canvas(&self, item: u32) -> bool {
        u16::try_from(item).is_ok_and(|i| self.canvases.contains(&i))
    }

    pub fn select_canvas(&mut self, item: u32) {
        self.primary = self.is_canvas(item).then_some(item as u16);
    }

    /// A mask has its own payload and properties, without a codec packet slot.
    pub fn mask(&mut self, item: u32, size: (u32, u32), data: Vec<u8>) -> Result<()> {
        if size.0 == 0 || size.1 == 0 || u64::from(size.0) * u64::from(size.1) != data.len() as u64
        {
            return Err(Invalid("mask dimensions"));
        }
        self.add_metadata(item, *b"mski", &[], &[], data)?;
        self.canvases.insert(id(item)?);
        self.property(item, item, *b"mskC", vec![0, 0, 0, 0, 8], true)?;
        self.property(
            item,
            item,
            *b"ispe",
            super::grid::ispe(size).to_vec(),
            false,
        )?;
        self.property(item, item, *b"pixi", vec![0, 0, 0, 0, 1, 8], false)
    }

    pub fn grid(
        &mut self,
        item: u32,
        size: (u32, u32),
        columns: u32,
        rows: u32,
        inputs: &[u32],
    ) -> Result<()> {
        if !(1..=256).contains(&columns)
            || !(1..=256).contains(&rows)
            || (columns * rows) as usize != inputs.len()
        {
            return Err(Invalid("grid dimensions"));
        }
        super::grid::check_size(size)?;
        let packet = super::grid::descriptor(size, columns, rows).to_vec();
        self.canvas(item, size, *b"grid", packet, inputs)
    }

    pub fn overlay(
        &mut self,
        item: u32,
        size: (u32, u32),
        background: [u16; 4],
        layers: &[crate::OverlayLayer],
    ) -> Result<()> {
        if layers.is_empty() || layers.len() > crate::MAX_OVERLAY_LAYERS {
            return Err(Invalid("overlay layers"));
        }
        let packet = super::grid::overlay::descriptor(size, background, layers);
        let inputs = layers.iter().map(|l| l.id).collect::<Vec<_>>();
        self.canvas(item, size, *b"iovl", packet, &inputs)
    }

    fn canvas(
        &mut self,
        item: u32,
        size: (u32, u32),
        kind: [u8; 4],
        packet: Vec<u8>,
        inputs: &[u32],
    ) -> Result<()> {
        if size.0 == 0 || size.1 == 0 || inputs.contains(&item) {
            return Err(Invalid("invalid canvas"));
        }
        self.add_metadata(item, kind, &[], &[], packet)?;
        self.canvases.insert(id(item)?);
        self.reference(item, *b"dimg", item, inputs)?;
        for &input in inputs {
            self.hidden.insert(id(input)?);
        }
        self.property(
            item,
            item,
            *b"ispe",
            super::grid::ispe(size).to_vec(),
            false,
        )
    }

    /// Borrow a staged generic item before there is a primary image to mux.
    #[doc(hidden)]
    pub fn metadata_ids(&self) -> impl Iterator<Item = u32> + '_ {
        self.items.keys().copied().map(u32::from)
    }
    #[doc(hidden)]
    pub fn metadata_kind(&self, item: u32) -> Option<[u8; 4]> {
        Some(self.items.get(&id(item).ok()?)?.kind)
    }
    #[doc(hidden)]
    pub fn metadata_payload(&self, item: u32) -> Option<&[u8]> {
        Some(&self.items.get(&id(item).ok()?)?.data)
    }
    #[doc(hidden)]
    pub fn metadata_fields(&self, item: u32) -> Option<(&[u8], &[u8])> {
        let key = id(item).ok()?;
        let name = self.names.get(&key).map_or(&[][..], |n| n.as_ref());
        Some((name, &self.items.get(&key)?.fields))
    }
    #[doc(hidden)]
    pub fn metadata_properties(&self, item: u32) -> Vec<crate::BoxView<'_>> {
        self.properties
            .iter()
            .filter(|p| u32::from(p.id) == item)
            .map(|p| crate::BoxView {
                kind: p.kind,
                payload: &p.payload,
                payload_offset: 0,
            })
            .collect()
    }

    #[doc(hidden)]
    pub fn check_draft(&self, limit: usize) -> Result<()> {
        let mut data = self
            .items
            .values()
            .map(|m| m.fields.len() + m.data.len())
            .chain(self.names.values().map(|s| s.len()))
            .chain(self.properties.iter().map(|p| p.payload.len()));
        data.try_fold(limit.min(MAX_BYTES), |n, size| n.checked_sub(size))
            .ok_or(Limit)?;
        Ok(())
    }
    pub fn metadata_count(&self) -> usize {
        self.items.len()
    }
    pub fn reserved_tracks(&self) -> usize {
        self.tracks.len()
    }
    pub fn set_property_limit(&mut self, limit: u32) {
        self.property_limit = Some(if limit == 0 {
            MAX_ITEMS
        } else {
            (limit as usize).saturating_add(1).min(MAX_ITEMS)
        });
    }
    pub fn reserve_track(&mut self, track: u32) -> Result<()> {
        self.tracks.insert(id(track)?);
        Ok(())
    }
    pub fn add_metadata(
        &mut self,
        item: u32,
        kind: [u8; 4],
        label: &[u8],
        encoding: &[u8],
        data: Vec<u8>,
    ) -> Result<()> {
        let key = id(item)?;
        if self.items.contains_key(&key) || label.contains(&0) || encoding.contains(&0) {
            return Err(Invalid("metadata fields"));
        }
        if label.len() + encoding.len() > MAX_BYTES || data.len() > MAX_BYTES {
            return Err(Limit);
        }
        let mut fields = Vec::new();
        if matches!(&kind, b"mime" | b"uri ") {
            fields.extend_from_slice(label);
            fields.push(0);
            if &kind == b"mime" {
                fields.extend_from_slice(encoding);
                fields.push(0);
            }
        }
        self.items.insert(
            key,
            Metadata {
                kind,
                fields: fields.into(),
                data: data.into(),
            },
        );
        Ok(())
    }
    pub fn name(&mut self, item: u32, name: &[u8]) -> Result<()> {
        if name.contains(&0) || name.len() > MAX_BYTES {
            return Err(Invalid("item name"));
        }
        self.names.insert(id(item)?, name.into());
        Ok(())
    }
    pub fn set_last_essential(&mut self, essential: bool) -> Result<usize> {
        let last = self.properties.last_mut().ok_or(Invalid("property"))?;
        last.essential = essential;
        Ok(self.properties.len() - 1)
    }
    pub fn restore_essential(&mut self, positions: &[usize]) -> Result<()> {
        for &pos in positions {
            self.properties
                .get_mut(pos)
                .ok_or(Invalid("property"))?
                .essential = true;
        }
        Ok(())
    }
    pub fn property(
        &mut self,
        through: u32,
        item: u32,
        kind: [u8; 4],
        payload: Vec<u8>,
        essential: bool,
    ) -> Result<()> {
        if payload.len() > MAX_BYTES || self.properties.len() >= MAX_PROPERTIES * MAX_ITEMS {
            return Err(Limit);
        }
        self.properties.push(Property {
            through: id(through)?,
            id: id(item)?,
            kind,
            payload: payload.into(),
            essential,
        });
        Ok(())
    }
    pub fn reference(&mut self, through: u32, kind: [u8; 4], from: u32, to: &[u32]) -> Result<()> {
        if self.refs.len() >= MAX_ITEMS || to.is_empty() || to.len() > MAX_ITEMS {
            return Err(Limit);
        }
        let targets = to.iter().map(|&v| id(v)).collect::<Result<Vec<_>>>()?;
        if &kind == b"dimg" {
            let from = id(from)?;
            if self.refs.iter().any(|g| g.from == from && g.kind == kind) {
                return Err(Invalid("duplicate dimg"));
            }
            match self.items.get(&from).map(|i| &i.kind) {
                Some(b"tmap") => {
                    let &[base, gain] = targets.as_slice() else {
                        return Err(Invalid("tmap pair"));
                    };
                    if self.tone.is_some() || base == gain || targets.contains(&from) {
                        return Err(Invalid("ambiguous tmap pair"));
                    }
                    self.tone = Some((from, base, gain));
                    self.hidden.insert(gain);
                }
                Some(b"iden") if targets.len() != 1 => return Err(Invalid("identity input count")),
                Some(b"grid" | b"iovl" | b"iden") => {}
                _ => return Err(Invalid("invalid derived source")),
            }
        }
        self.refs.push(Group {
            through: id(through)?,
            kind,
            from: id(from)?,
            to: targets.into(),
        });
        Ok(())
    }
    pub(super) fn check(&self, count: usize, base: &[Reference]) -> Result<()> {
        if count > MAX_ITEMS || self.refs.len() + base.len() > MAX_ITEMS {
            return Err(Limit);
        }
        let missing = |i: &u16| *i as usize > count || self.tracks.contains(i);
        if self.tracks.iter().any(|&id| id as usize > count)
            || self.items.keys().any(missing)
            || self.names.keys().any(missing)
            || self
                .refs
                .iter()
                .any(|g| g.through as usize > count || missing(&g.from) || g.to.iter().any(missing))
            || self
                .properties
                .iter()
                .any(|p| p.through as usize > count || missing(&p.id) || p.id > p.through)
        {
            return Err(Invalid("missing target item"));
        }
        Ok(())
    }
}
