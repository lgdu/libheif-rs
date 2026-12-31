// SPDX-License-Identifier: LGPL-3.0-or-later
//! Edits to the directory of an existing file. The file type is emitted
//! before calculating any absolute item or movie chunk positions.
use super::{
    BTreeMap, BTreeSet, Error, MAX_ITEMS, Reader, RegionWriter, Result, Writer, children, unique,
};
use crate::{Brand, FileType, ImageIndex};

#[derive(Default)]
pub(super) struct Edits {
    file_type: Option<Vec<u8>>,
    primary: Option<u16>,
    pub display: BTreeMap<(u32, usize), Option<Vec<u8>>>,
    pub added: BTreeMap<(u32, Brand), Vec<u8>>,
}

fn check_display(kind: &Brand, data: Option<&[u8]>) -> Result<()> {
    let len = match kind {
        b"clli" => 4,
        b"mdcv" => 24,
        b"amve" | b"pasp" | b"ndwt" => 8,
        _ => return Err(Error::Unsupported("display property")),
    };
    let Some(bytes) = data else {
        return Ok(());
    };
    if bytes.len() != len
        || (kind == b"ndwt" && bytes[..4] != [0; 4])
        || (kind == b"pasp" && bytes.chunks_exact(4).any(|p| p == [0; 4]))
    {
        return Err(Error::Invalid("display property"));
    }
    Ok(())
}

impl RegionWriter<'_> {
    /// Append a compatible brand once. Existing entries, duplicates in the
    /// input, the major brand and the minor version retain their original
    /// order and values. The caller must ensure conformance to the brand.
    pub fn add_compatible_brand(&mut self, brand: Brand) -> Result<()> {
        let bytes = self
            .directory
            .file_type
            .as_deref()
            .unwrap_or(self.index.file);
        let ty = FileType::parse(bytes).map_err(|_| Error::Invalid("file type"))?;
        if ty.compatible_brands().any(|b| b == brand) {
            return Ok(());
        }
        let brands = ty.compatible_brands().chain([brand]).collect::<Vec<_>>();
        let ty =
            FileType::new(ty.major_brand, ty.minor_version, &brands).map_err(|_| Error::Limit)?;
        self.set_file_type(ty)
    }

    /// Replace the entire file type including previously appended brands.
    /// Use when a new primary requires a different codec brand. Both item
    /// locations and movie offsets are recalculated on output.
    pub fn set_file_type(&mut self, ty: FileType<'_>) -> Result<()> {
        let mut bytes = Vec::new();
        ty.write_to(&mut bytes).map_err(|_| Error::Limit)?;
        self.directory.file_type = Some(bytes);
        Ok(())
    }

    /// Select an existing top-level image. Does not change brands, item IDs,
    /// visibility or track references. The caller must ensure the current
    /// brands permit the new primary.
    pub fn set_primary_image(&mut self, id: u32) -> Result<()> {
        if !self.index.top_level_images().any(|i| i.id == id) {
            return Err(Error::Invalid("primary image"));
        }
        self.directory.primary = Some(u16::try_from(id).map_err(|_| Error::Limit)?);
        Ok(())
    }

    /// Replace or remove a single display property by its one-based position
    /// in the input item's association list. Other associations of the same
    /// property are unaffected. Payloads are the raw big-endian box contents
    /// (without size or type) of clli, mdcv, amve, ndwt or pasp.
    pub fn edit_display_property(
        &mut self,
        id: u32,
        property: usize,
        data: Option<&[u8]>,
    ) -> Result<()> {
        if !self.index.item(id).is_some_and(|i| i.is_image) || property == 0 {
            return Err(Error::Invalid("image property"));
        }
        let props = self.index.associated_properties(id)?;
        let current = props
            .get(property - 1)
            .ok_or(Error::Missing("image property"))?;
        check_display(&current.kind, data)?;
        let key = (id, property);
        let previous = self
            .directory
            .display
            .get(&key)
            .and_then(Option::as_deref)
            .map_or(0, <[u8]>::len);
        self.remaining = (self.remaining + previous)
            .checked_sub(data.map_or(0, <[u8]>::len))
            .ok_or(Error::Limit)?;
        self.directory.display.insert(key, data.map(<[u8]>::to_vec));
        Ok(())
    }

    /// Set a display field only on the selected item, even when the source
    /// property is shared. Collapse duplicates rather than leaving a stale
    /// value that first-property and last-property readers interpret differently.
    pub fn set_display_property(&mut self, id: u32, kind: Brand, payload: &[u8]) -> Result<()> {
        if !self.index.item(id).is_some_and(|item| item.is_image) {
            return Err(Error::Invalid("display item"));
        }
        check_display(&kind, Some(payload))?;
        let mut replaced = false;
        for (i, prop) in self.index.associated_properties(id)?.iter().enumerate() {
            if prop.kind == kind {
                self.edit_display_property(id, i + 1, (!replaced).then_some(payload))?;
                replaced = true;
            }
        }
        if !replaced {
            let key = (id, kind);
            let old = self.directory.added.get(&key).map_or(0, Vec::len);
            self.remaining = (self.remaining + old)
                .checked_sub(payload.len())
                .ok_or(Error::Limit)?;
            self.directory.added.insert(key, payload.to_vec());
        }
        Ok(())
    }

    pub(super) fn write_type(&self, w: &mut Writer) -> Result<()> {
        if let Some(bytes) = &self.directory.file_type {
            w.0.extend_from_slice(bytes);
        } else {
            w.leaf(b"ftyp", super::required(self.index.file, b"ftyp")?);
        }
        Ok(())
    }

    pub(super) fn write_primary(&self, w: &mut Writer) -> Result<()> {
        if let Some(id) = self.directory.primary {
            let pitm = w.start(b"pitm");
            w.u32(0);
            w.u16(id);
            w.end(pitm);
        } else if let Some(pitm) = unique(self.index.meta, b"pitm")? {
            w.leaf(b"pitm", pitm);
        }
        Ok(())
    }

    /// Finalize and validate the edits before the first write. Short writes
    /// and interruptions follow the standard write_all contract. This method
    /// buffers the complete result so a failing sink can be retried.
    pub fn write_to(&self, mut output: impl std::io::Write) -> std::io::Result<()> {
        let data = self
            .write()
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        output.write_all(&data)
    }

    /// Apply simultaneous item-ID changes to a self-contained still directory.
    /// IDs in the edit operations always refer to the original numbering.
    /// Existing and newly added items may be swapped, but the final mapping
    /// must be injective. Movie track namespaces are deliberately excluded.
    /// The editor updates BMFF associations and references, not numbers
    /// embedded in arbitrary user payloads.
    pub fn write_with_item_ids(&self, changes: &[(u32, u32)]) -> Result<Vec<u8>> {
        if changes.is_empty() {
            return self.write();
        }
        if changes.len() > MAX_ITEMS {
            return Err(Error::Limit);
        }
        if unique(self.index.file, b"moov")?.is_some() {
            return Err(Error::Unsupported("movie item renumbering"));
        }
        if self.preserve.is_some() {
            if let Some(groups) = unique(self.index.meta, b"grpl")? {
                super::check_groups(&self.index, groups, false)?;
            }
        }
        let mut output = self.write()?;
        let index = ImageIndex::parse(&output)?;
        let mut ids = BTreeMap::new();
        for &(from, to) in changes {
            if index.item(from).is_none()
                || to == 0
                || to > u16::MAX as u32
                || ids.insert(from, to).is_some()
            {
                return Err(Error::Invalid("item ID change"));
            }
        }
        let mut used = BTreeSet::new();
        for i in index.items() {
            if !used.insert(*ids.get(&i.id).unwrap_or(&i.id)) {
                return Err(Error::Invalid("duplicate item ID"));
            }
        }
        let mut map = Relocation { ids, used };
        // Keep all field widths, property indices and packet positions fixed.
        // A preserved directory can contain idat and multiple extents.
        let meta = children(&output).nth(1).ok_or(Error::Missing("meta"))??;
        if &meta.kind != b"meta" {
            return Err(Error::Missing("meta"));
        }
        let start = meta.payload_offset;
        let mut copy = meta.payload.to_vec();
        map.update(&mut copy)?;
        output[start..start + copy.len()].copy_from_slice(&copy);
        ImageIndex::parse(&output)?;
        Ok(output)
    }
}

struct Relocation {
    ids: BTreeMap<u32, u32>,
    used: BTreeSet<u32>,
}

fn word(data: &mut [u8], at: usize, n: usize) -> Result<&mut [u8]> {
    data.get_mut(at..)
        .and_then(|v| v.get_mut(..n))
        .ok_or(Error::Truncated)
}

fn each(data: &mut [u8], mut f: impl FnMut(Brand, &mut [u8]) -> Result<()>) -> Result<()> {
    let mut offset = 0;
    while offset < data.len() {
        let b = children(&data[offset..]).next().ok_or(Error::Truncated)??;
        let kind = b.kind;
        let from = offset + b.payload_offset;
        offset = from + b.payload.len();
        f(kind, &mut data[from..offset])?;
    }
    Ok(())
}

impl Relocation {
    fn item(&self, data: &mut [u8], at: usize, n: usize) -> Result<()> {
        let field = word(data, at, n)?;
        let old = Reader(field).uint(n)? as u32;
        if let Some(value) = self.ids.get(&old) {
            field.copy_from_slice(&value.to_be_bytes()[4 - n..]);
        }
        Ok(())
    }

    fn update(&mut self, meta: &mut [u8]) -> Result<()> {
        each(meta.get_mut(4..).ok_or(Error::Truncated)?, |kind, p| {
            match &kind {
                b"pitm" => self.item(p, 4, if p.first() == Some(&0) { 2 } else { 4 })?,
                b"iinf" => each(p.get_mut(6..).ok_or(Error::Truncated)?, |_, i| {
                    self.item(i, 4, if i.first() == Some(&3) { 4 } else { 2 })
                })?,
                b"iloc" => {
                    // Both writers emit 32-bit offset/length pairs without
                    // base or index fields. Version 1 adds a construction method.
                    let header = match p.first() {
                        Some(0) => 6,
                        Some(1) => 8,
                        _ => return Err(Error::Invalid("location version")),
                    };
                    if word(p, 4, 2)? != [0x44, 0] {
                        return Err(Error::Invalid("location widths"));
                    }
                    let count = Reader(word(p, 6, 2)?).uint(2)?;
                    let mut pos = 8;
                    for _ in 0..count {
                        self.item(p, pos, 2)?;
                        let extents = Reader(word(p, pos + header - 2, 2)?).uint(2)?;
                        pos += header + 8 * extents;
                    }
                    if pos != p.len() {
                        return Err(Error::Invalid("location table size"));
                    }
                }
                b"iprp" => each(p, |t, ipma| {
                    if &t != b"ipma" {
                        return Ok(());
                    }
                    let mut rows = BTreeMap::new();
                    let mut r = Reader(ipma);
                    let (version, _) = r.full(1, 0)?;
                    let width = if version == 0 { 2 } else { 4 };
                    for _ in 0..r.uint(4)? {
                        let id = r.uint(width)? as u32;
                        let n = r.uint(1)?;
                        let fields = r.take(n)?;
                        if rows
                            .insert(*self.ids.get(&id).unwrap_or(&id), fields)
                            .is_some()
                        {
                            return Err(Error::Invalid("property owner collision"));
                        }
                    }
                    r.end()?;
                    let mut output = Vec::new();
                    for (id, fields) in rows {
                        output.extend(&id.to_be_bytes()[4 - width..]);
                        output.push(fields.len() as u8);
                        output.extend(fields);
                    }
                    word(ipma, 8, output.len())?.copy_from_slice(&output);
                    Ok(())
                })?,
                b"iref" => {
                    let n = if p.first() == Some(&0) { 2 } else { 4 };
                    each(p.get_mut(4..).ok_or(Error::Truncated)?, |_, r| {
                        self.item(r, 0, n)?;
                        let count = Reader(word(r, n, 2)?).uint(2)?;
                        for j in 0..count {
                            self.item(r, n + 2 + j * n, n)?;
                        }
                        Ok(())
                    })?;
                }
                b"grpl" => each(p, |_, g| {
                    let id = Reader(word(g, 4, 4)?).uint(4)? as u32;
                    if !self.used.insert(id) {
                        return Err(Error::Invalid("entity ID collision"));
                    }
                    let count = Reader(word(g, 8, 4)?).uint(4)?;
                    for j in 0..count {
                        self.item(g, 12 + 4 * j, 4)?;
                    }
                    Ok(())
                })?,
                _ => {}
            }
            Ok(())
        })
    }
}
