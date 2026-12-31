// SPDX-License-Identifier: LGPL-3.0-or-later
//! Resolution groups are metadata. Never concatenate a "base" target with
//! the selected packet or infer membership from the reference by itself.
use super::{Error, ImageIndex, MAX_ITEMS, Reader, Result, children, item_type, required, unique};
use std::collections::BTreeSet;

/// One entry in a `pymd` group, with actual counts instead of minus-one fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PyramidLayer {
    pub id: u32,
    pub binning: u16,
    pub rows: u32,
    pub columns: u32,
}

/// A resolution group in file order. The last image is its base.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pyramid {
    pub id: u32,
    pub tile_width: u16,
    pub tile_height: u16,
    pub layers: Vec<PyramidLayer>,
}

fn parse(data: &[u8]) -> Result<Pyramid> {
    let mut r = Reader(data);
    r.full(0, 0)?;
    let id = r.uint(4)? as u32;
    let count = r.uint(4)?;
    if !(1..=MAX_ITEMS).contains(&count) {
        return Err(Error::Invalid("pyramid layer count"));
    }
    let ids = r.take(count * 4)?;
    let tile_width = r.uint(2)? as u16;
    let tile_height = r.uint(2)? as u16;
    let mut seen = BTreeSet::new();
    let mut layers = Vec::with_capacity(count);
    for bytes in ids.chunks_exact(4) {
        let id = Reader(bytes).uint(4)? as u32;
        if id == 0 || !seen.insert(id) {
            return Err(Error::Invalid("pyramid layer ID"));
        }
        layers.push(PyramidLayer {
            id,
            binning: r.uint(2)? as u16,
            rows: r.uint(2)? as u32 + 1,
            columns: r.uint(2)? as u32 + 1,
        });
    }
    r.end()?;
    Ok(Pyramid {
        id,
        tile_width,
        tile_height,
        layers,
    })
}

fn read(meta: &[u8]) -> Result<Vec<Pyramid>> {
    let mut out = Vec::new();
    let Some(groups) = unique(meta, b"grpl")? else {
        return Ok(out);
    };
    let mut remaining = MAX_ITEMS;
    let mut ids = BTreeSet::new();
    for child in children(groups) {
        let child = child?;
        if &child.kind == b"pymd" {
            let group = parse(child.payload)?;
            if !ids.insert(group.id) {
                return Err(Error::Invalid("duplicate pyramid group ID"));
            }
            remaining = remaining
                .checked_sub(group.layers.len())
                .ok_or(Error::Limit)?;
            out.push(group);
        }
    }
    Ok(out)
}

pub(super) fn base_link(meta: &[u8], id: usize, base: usize, kind: [u8; 4]) -> Result<bool> {
    if !matches!(&kind, b"av01" | b"hvc1" | b"grid") || id == base {
        return Ok(false);
    }
    let valid = read(meta)?.into_iter().any(|group| {
        group.layers.last().is_some_and(|l| l.id as usize == base)
            && group.layers.iter().any(|l| l.id as usize == id)
    });
    if !valid {
        return Ok(false);
    }
    let iinf = required(meta, b"iinf")?;
    let target = item_type(iinf, base)?;
    if kind == target {
        return Ok(true);
    }
    // A pyramid can have a coded preview and a tiled base. A base
    // reference describes resolution, not an elementary-stream dependency.
    // Verify the actual grid tile types before allowing the mixed layout.
    let (grid, codec) = match (&kind, &target) {
        (b"grid", b"hvc1" | b"av01") => (id, target),
        (b"hvc1" | b"av01", b"grid") => (base, kind),
        _ => return Ok(false),
    };
    let mut types = std::collections::BTreeMap::new();
    super::visit_items(iinf, |_, _, id, mut r| {
        let protection = r.uint(2)?;
        let kind = r.fourcc()?;
        if protection == 0 && types.insert(id, kind).is_some() {
            return Err(Error::Invalid("duplicate item ID"));
        }
        Ok(())
    })?;
    let mut refs = Reader(required(meta, b"iref")?);
    let n = super::id_size(refs.full(1, 0)?.0 == 1);
    let mut found = false;
    for edge in children(refs.0) {
        let edge = edge?;
        let mut r = Reader(edge.payload);
        if &edge.kind != b"dimg" || r.uint(n)? != grid {
            continue;
        }
        let count = r.uint(2)?;
        if found || !(1..=MAX_ITEMS).contains(&count) {
            return Ok(false);
        }
        for _ in 0..count {
            if types.get(&r.uint(n)?) != Some(&codec) {
                return Ok(false);
            }
        }
        r.end()?;
        found = true;
    }
    Ok(found)
}

impl ImageIndex<'_> {
    /// Enumerate resolution groups without reading any coded data.
    pub fn pyramids(&self) -> Result<Vec<Pyramid>> {
        let groups = read(self.meta)?;
        for layer in groups.iter().flat_map(|p| &p.layers) {
            if !self
                .item(layer.id)
                .is_some_and(|i| i.is_image && !i.protected)
            {
                return Err(Error::Missing("pyramid image"));
            }
        }
        Ok(groups)
    }

    /// Choose the smallest displayed layer meeting both requested bounds.
    /// Falls back to the largest layer when upscaling would be required.
    pub fn select_pyramid_layer(&self, group: u32, size: (u32, u32)) -> Result<PyramidLayer> {
        let pyramid = self
            .pyramids()?
            .into_iter()
            .find(|p| p.id == group)
            .ok_or(Error::Missing("pyramid group"))?;
        let mut choice = None;
        let mut last = (0, 0);
        for entry in &pyramid.layers {
            let (_, d, _) = self.directory_geometry(entry.id)?;
            if d.0 == 0 || d.1 == 0 || d.0 < last.0 || d.1 < last.1 {
                return Err(Error::Invalid("pyramid dimensions"));
            }
            if d.0 >= size.0 && d.1 >= size.1 {
                choice.get_or_insert(*entry);
            }
            last = d;
        }
        choice
            .or_else(|| pyramid.layers.last().copied())
            .ok_or(Error::Missing("pyramid image"))
    }
}
