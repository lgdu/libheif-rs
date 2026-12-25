// SPDX-License-Identifier: LGPL-3.0-or-later
//! Copy only the selected mask's dependency closure. No colour conversion.
use super::*;
use crate::item::item_data;

pub(super) struct Imported {
    pub kind: [u8; 4],
    props: Vec<([u8; 4], Vec<u8>, bool)>,
}

impl RegionWriter<'_> {
    /// Import the primary image of a second file as a hidden mask. Its AV1
    /// or HEVC codec may differ from the annotated picture. Dependencies
    /// must be opaque. Shared tiles are stored once. Use the returned ID in
    /// [Region::ReferencedMask]. The source's unrelated items are not copied.
    pub fn add_encoded_mask(&mut self, file: &[u8]) -> Result<u32> {
        let source = ImageIndex::parse(file)?;
        let root = source.primary_id();
        match &source.item(root).ok_or(Error::Missing("mask"))?.kind {
            b"grid" | b"iden" => {
                source.derived_image(root)?;
            }
            b"iovl" => {
                source.overlay_image(root)?;
            }
            b"av01" | b"hvc1" => {
                source.resolve(root)?;
            }
            _ => return Err(Error::Unsupported("encoded mask")),
        }
        let mut ids = BTreeMap::new();
        let mut todo = vec![root];
        let first = self.index.items().last().ok_or(Error::Missing("image"))?.id
            + 1
            + self.additions.len() as u32;
        while let Some(id) = todo.pop() {
            if ids.contains_key(&id) {
                continue;
            }
            let n = u16::try_from(first + ids.len() as u32).map_err(|_| Error::Limit)?;
            ids.insert(id, n);
            if source.auxiliary_images(id).next().is_some() {
                return Err(Error::Unsupported("mask auxiliary"));
            }
            todo.extend(source.derived_inputs_for(id, false)?);
        }
        if self.index.items().len() + self.additions.len() + ids.len() > MAX_ITEMS {
            return Err(Error::Limit);
        }
        let mut budget = self.remaining;
        let mut attrs = BTreeMap::new();
        visit_associations(required(source.meta, b"iprp")?, |id, a| {
            if !ids.contains_key(&id) {
                return Ok(());
            }
            let mut props = Vec::new();
            a.for_each(|b, essential| {
                budget = budget.checked_sub(b.payload.len()).ok_or(Error::Limit)?;
                props.push((b.kind, b.payload.to_vec(), essential));
                Ok(())
            })?;
            if attrs.insert(id, props).is_some() {
                return Err(Error::Invalid("duplicate mask properties"));
            }
            Ok(())
        })?;
        let mut parts = Vec::new();
        for (&id, &new) in &ids {
            let kind = source.item(id).ok_or(Error::Missing("mask item"))?.kind;
            let props = attrs.remove(&id).ok_or(Error::Missing("mask properties"))?;
            let data = if &kind == b"iden" {
                Vec::new()
            } else {
                item_data(file, source.meta, id as usize, budget)?.into_owned()
            };
            budget -= data.len();
            let refs = source
                .derived_inputs_for(id, false)?
                .map(|child| ids[&child])
                .collect();
            parts.push((
                Addition {
                    id: new,
                    data,
                    mime: None,
                    mask: None,
                    targets: vec![],
                    refs,
                },
                Imported { kind, props },
            ));
        }
        parts.sort_by_key(|(a, _)| a.id);
        for (a, meta) in parts {
            self.imported.insert(a.id, meta);
            self.additions.push(a);
        }
        self.remaining = budget;
        Ok(first)
    }

    pub(super) fn write_imported(
        &self,
        w: &mut Writer,
        links: &mut BTreeMap<u32, Vec<u8>>,
        mut n: usize,
    ) -> Result<()> {
        let mut unique = BTreeMap::new();
        for (&id, item) in &self.imported {
            let fields = links.entry(u32::from(id)).or_default();
            for (kind, bytes, essential) in &item.props {
                let key = (kind, bytes);
                let idx = if let Some(&idx) = unique.get(&key) {
                    idx
                } else {
                    n += 1;
                    if n > MAX_PROPERTIES {
                        return Err(Error::Limit);
                    }
                    w.leaf(kind, bytes);
                    unique.insert(key, n as u8);
                    n as u8
                };
                if fields.iter().any(|v| v & 127 == idx) {
                    return Err(Error::Invalid("duplicate mask property"));
                }
                fields.push(idx | if *essential { 128 } else { 0 });
            }
        }
        Ok(())
    }
}
