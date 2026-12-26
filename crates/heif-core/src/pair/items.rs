// SPDX-License-Identifier: LGPL-3.0-or-later
//! Sparse additions to an image collection. IDs here include metadata, while
//! the codec's image slots are dense. Resolve the mapping only at serialization.
use super::{Invalid, Limit, MAX_BYTES, Reference, Result};
use crate::item::{MAX_ITEMS, MAX_PROPERTIES};
use std::{collections::BTreeMap, sync::Arc};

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
    pub(super) items: BTreeMap<u16, Metadata>,
    pub(super) names: BTreeMap<u16, Arc<[u8]>>,
    pub(super) properties: Vec<Property>,
    pub(super) refs: Vec<Group>,
}

fn id(value: u32) -> Result<u16> {
    if value == 0 || value as usize > MAX_ITEMS {
        return Err(Invalid("item id"));
    }
    Ok(value as u16)
}

impl StillEdits {
    pub fn metadata_count(&self) -> usize {
        self.items.len()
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
        let missing = |&i: &u16| i as usize > count;
        if self.items.keys().any(missing)
            || self.names.keys().any(missing)
            || self
                .refs
                .iter()
                .any(|g| missing(&g.through) || missing(&g.from) || g.to.iter().any(missing))
            || self
                .properties
                .iter()
                .any(|p| missing(&p.through) || p.id > p.through)
        {
            return Err(Invalid("missing target item"));
        }
        Ok(())
    }
}
