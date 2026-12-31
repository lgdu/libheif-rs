// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{ImageCollection, Invalid, Limit, Result, StillEdits};
use crate::{ImageIndex, ItemError::Unsupported, Pyramid, PyramidLayer};
use std::collections::BTreeSet;

impl StillEdits {
    /// The directory snapshot must come from this edit set before the new
    /// group is added. Publish the new records and base links atomically.
    #[doc(hidden)]
    pub fn add_pyramid(&mut self, index: &ImageIndex<'_>, ids: &[u32]) -> Result<u32> {
        self.add_pyramid_with_group(index, ids, self.pyramids.len() as u32 + 1)
    }

    /// The C writer may share the ID namespace with tracks and images.
    #[doc(hidden)]
    pub fn add_pyramid_with_group(
        &mut self,
        index: &ImageIndex<'_>,
        ids: &[u32],
        group_id: u32,
    ) -> Result<u32> {
        if group_id == 0 || self.pyramids.iter().any(|p| p.id == group_id) {
            return Err(Invalid("pyramid group ID"));
        }
        if ids.is_empty() || ids.len() > 64 {
            return Err(Invalid("pyramid layer count"));
        }
        let mut seen = BTreeSet::new();
        let mut entries = Vec::with_capacity(ids.len());
        let mut format = None;
        for &id in ids {
            let info = index.item(id).ok_or(Invalid("pyramid image"))?;
            if !seen.insert(id)
                || self
                    .pyramids
                    .iter()
                    .flat_map(|p| &p.layers)
                    .any(|l| l.id == id)
            {
                return Err(Invalid("duplicate pyramid layer ID"));
            }
            if !info.is_top_level()
                || info.protected
                || index
                    .references()
                    .any(|e| e.from == id && &e.kind == b"base")
            {
                return Err(Unsupported("pyramid layer"));
            }
            let (_, size, _) = index.directory_geometry(id)?;
            let (tile, rows, columns, codec) = match &info.kind {
                b"hvc1" | b"av01" => (size, 1, 1, info.kind),
                b"grid" => {
                    let grid = index.selected_grid(id)?;
                    (
                        grid.tile_dimensions()?,
                        grid.rows,
                        grid.columns,
                        grid.tiles
                            .first()
                            .ok_or(Invalid("empty pyramid grid"))?
                            .kind,
                    )
                }
                _ => return Err(Unsupported("pyramid image type")),
            };
            if !matches!(&codec, b"hvc1" | b"av01")
                || format.replace(codec).is_some_and(|k| k != codec)
            {
                return Err(Unsupported("pyramid layer codec"));
            }
            if size.0 == 0 || size.1 == 0 {
                return Err(Invalid("pyramid dimensions"));
            }
            entries.push((
                size,
                tile,
                PyramidLayer {
                    id,
                    rows,
                    columns,
                    binning: 1,
                },
            ));
        }
        entries.sort_by_key(|entry| entry.0);
        if entries.windows(2).any(|w| w[0].0.1 > w[1].0.1) {
            return Err(Invalid("pyramid dimensions"));
        }
        let &((width, _), (tw, th), base) = entries.last().ok_or(Invalid("pyramid image"))?;
        let mut group = Pyramid {
            id: group_id,
            tile_width: tw.try_into().map_err(|_| Limit)?,
            tile_height: th.try_into().map_err(|_| Limit)?,
            layers: Vec::with_capacity(ids.len()),
        };
        let mut next = self.clone();
        let through = index.items().last().ok_or(Invalid("empty collection"))?.id;
        for ((w, _), _, mut layer) in entries {
            layer.binning = (width / w).try_into().map_err(|_| Limit)?;
            if layer.id != base.id {
                next.reference(through, *b"base", layer.id, &[base.id])?;
            }
            group.layers.push(layer);
        }
        let id = group.id;
        next.pyramids.push(group);
        *self = next;
        Ok(id)
    }
}

impl ImageCollection<'_> {
    /// Add one pyramid of up to 64 same-codec independent images. Layer
    /// order is inferred from the visible dimensions, irrespective of IDs.
    pub fn write_pyramid(&self, ids: &[u32]) -> Result<Vec<u8>> {
        self.write_pyramids(&[ids])
    }

    /// Write disjoint pyramids in caller-supplied group order. Resolution
    /// ordering, duplicate IDs and base links are checked within the same
    /// transaction, without reserializing the collection for each group.
    pub fn write_pyramids(&self, groups: &[&[u32]]) -> Result<Vec<u8>> {
        if groups.is_empty() {
            return Err(Invalid("missing pyramid groups"));
        }
        let mut edits = StillEdits::default();
        let bytes = self.write()?;
        let index = ImageIndex::parse(&bytes)?;
        for &ids in groups {
            edits.add_pyramid(&index, ids)?;
        }
        drop(index);
        drop(bytes);
        self.write_with_items(&edits)
    }
}
