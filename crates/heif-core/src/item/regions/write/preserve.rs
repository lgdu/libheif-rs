// SPDX-License-Identifier: LGPL-3.0-or-later
//! Directory-only rewrites keep the layout of the media suffix. In particular
//! a fragment's data offsets and a cover sharing its first sample stay valid.
use super::{
    BTreeSet, Error, ImageIndex, Reader, RegionWriter, Result, Writer, children, unique,
    visit_locations,
};
use crate::{Boxes, FileType};

// Some writers include a self-contained DataInformationBox even when
// iloc uses reference index zero. Never import a URL or another data source.
pub(super) fn check_local_references(data: &[u8]) -> Result<()> {
    let mut boxes = children(data);
    let dref = boxes.next().ok_or(Error::Missing("dref"))??;
    if &dref.kind != b"dref" || boxes.next().is_some() {
        return Err(Error::Unsupported("non-local data information"));
    }
    let mut r = Reader(dref.payload);
    r.full(0, 0)?;
    let count = r.uint(4)?;
    let mut entries = children(r.0);
    for _ in 0..count {
        let entry = entries.next().ok_or(Error::Truncated)??;
        if &entry.kind != b"url " || entry.payload != [0, 0, 0, 1] {
            return Err(Error::Unsupported("non-local data reference"));
        }
    }
    if entries.next().is_some() {
        return Err(Error::Invalid("data reference count"));
    }
    Ok(())
}

struct Entry {
    id: u32,
    local: bool,
    ranges: Vec<(usize, usize)>,
}

impl ImageIndex<'_> {
    /// Check every local item, including unselected graph nodes, without
    /// decompressing any data. Aliased extents are charged for each use.
    pub fn validate_item_extents(&self, limit: usize) -> Result<()> {
        self.storage(limit).map(|_| ())
    }

    fn storage(&self, mut limit: usize) -> Result<Vec<Entry>> {
        let idat = unique(self.meta, b"idat")?;
        let mut media = Vec::new();
        for b in children(self.file) {
            let b = b?;
            if &b.kind == b"mdat" {
                media.push(b.payload_offset..b.payload_offset + b.payload.len());
            }
        }
        let mut seen = BTreeSet::new();
        let mut entries = Vec::new();
        visit_locations(self.meta, |id, loc| {
            let id = id as u32;
            let item = self.item(id).ok_or(Error::Missing("location item"))?;
            if !seen.insert(id) {
                return Err(Error::Invalid("duplicate location"));
            }
            if loc.external != 0 || loc.method > 1 || item.protected {
                return Err(Error::Unsupported("non-local or protected item"));
            }
            let local = loc.method == 1;
            let source = if local {
                idat.ok_or(Error::Missing("idat"))?
            } else {
                self.file
            };
            let mut r = Reader(loc.extents);
            let base = Reader(loc.base).uint(loc.base.len())?;
            let mut ranges = Vec::with_capacity(loc.num);
            for _ in 0..loc.num {
                r.take(loc.index)?;
                let start = base.checked_add(r.uint(loc.off)?).ok_or(Error::Limit)?;
                let length = r.uint(loc.len)?;
                let end = if length == 0 {
                    source.len()
                } else {
                    start.checked_add(length).ok_or(Error::Limit)?
                };
                if !local {
                    let pos = media.partition_point(|s| s.start <= start);
                    if pos == 0 || end > media[pos - 1].end {
                        return Err(Error::Invalid("extent outside mdat"));
                    }
                }
                if start == end && loc.num == 1 && &item.kind == b"iden" && !local {
                    // Empty identity images may point to the end of mdat.
                    continue;
                }
                if start >= end || end > source.len() {
                    return Err(Error::Truncated);
                }
                limit = limit.checked_sub(end - start).ok_or(Error::Limit)?;
                ranges.push((start, end - start));
            }
            entries.push(Entry { id, local, ranges });
            Ok(())
        })?;
        Ok(entries)
    }
}

// Only remove bytes of the discarded idat item that no other item uses.
// Every input extent, including duplicates and partial overlaps, was checked
// and charged by storage(). Keep unassigned padding and physical order.
fn detach(entries: &mut Vec<Entry>, id: u32) -> Vec<std::ops::Range<usize>> {
    let Some(pos) = entries.iter().position(|item| item.id == id) else {
        return Vec::new();
    };
    let removed = entries.remove(pos);
    if !removed.local || removed.ranges.is_empty() {
        return Vec::new();
    }
    let mut keep: Vec<_> = entries
        .iter()
        .filter(|e| e.local)
        .flat_map(|e| e.ranges.iter().copied())
        .collect();
    keep.sort_unstable();
    let mut keep = keep.into_iter().peekable();
    let mut spans = removed.ranges;
    spans.sort_unstable();
    spans.dedup_by(|next, prev| {
        if next.0 > prev.0 + prev.1 {
            return false;
        }
        prev.1 = prev.1.max(next.0 + next.1 - prev.0);
        true
    });
    let mut skip = Vec::new();
    let mut cursor = 0;
    for (start, len) in spans {
        let end = start + len;
        cursor = cursor.max(start);
        while cursor < end {
            let Some(&(at, size)) = keep.peek().filter(|(at, _)| *at < end) else {
                skip.push(cursor..end);
                cursor = end;
                break;
            };
            keep.next();
            if cursor < at {
                skip.push(cursor..at);
            }
            cursor = cursor.max(at + size);
        }
    }
    let mut total = 0;
    let shifts: Vec<_> = skip
        .iter()
        .map(|r| {
            total += r.len();
            (r.end, total)
        })
        .collect();
    for e in entries.iter_mut().filter(|e| e.local) {
        for (offset, _) in &mut e.ranges {
            let n = shifts.partition_point(|(end, _)| *end <= *offset);
            if n != 0 {
                *offset -= shifts[n - 1].1;
            }
        }
    }
    skip
}

impl RegionWriter<'_> {
    pub(super) fn finish_directory(
        &self,
        mut w: Writer,
        meta: usize,
        limit: usize,
        removed: Option<u32>,
    ) -> Result<Vec<u8>> {
        let file = self.index.file;
        let mut entries = self.index.storage(limit)?;
        let idat = unique(self.index.meta, b"idat")?;
        let mut appended = Vec::new();
        let skip = removed
            .map(|id| detach(&mut entries, id))
            .unwrap_or_default();
        let mut size = idat.map_or(0, <[u8]>::len) - skip.iter().map(|r| r.len()).sum::<usize>();
        for a in self.replacements.values().chain(&self.additions) {
            let slot = entries.iter().position(|e| e.id == u32::from(a.id));
            if slot.is_some() != self.replacements.contains_key(&a.id) {
                return Err(Error::Invalid("metadata location"));
            }
            let mut item = Entry {
                id: a.id.into(),
                local: true,
                ranges: Vec::new(),
            };
            if !a.data.is_empty() {
                item.ranges.push((size, a.data.len()));
                size = size.checked_add(a.data.len()).ok_or(Error::Limit)?;
                appended.push(a.data.as_slice());
            }
            if let Some(i) = slot {
                entries[i] = item;
            } else {
                entries.push(item);
            }
        }
        let extended = entries.iter().any(|e| e.local);
        let offsets = w.start(b"iloc");
        w.u32(u32::from(extended) << 24);
        w.u16(0x4400);
        w.u16(u16::try_from(entries.len()).map_err(|_| Error::Limit)?);
        let mut positions = Vec::new();
        let mut left = limit;
        for item in entries {
            w.u16(u16::try_from(item.id).map_err(|_| Error::Limit)?);
            if extended {
                w.u16(u16::from(item.local));
            }
            w.u16(0);
            w.u16(item.ranges.len() as u16);
            for (start, len) in item.ranges {
                left = left.checked_sub(len).ok_or(Error::Limit)?;
                if !item.local {
                    positions.push((w.0.len(), start));
                }
                w.u32(start as u32);
                w.u32(len as u32);
            }
        }
        w.end(offsets);
        if (idat.is_some() && skip.is_empty()) || size != 0 {
            if size.saturating_add(8) > limit.saturating_sub(w.0.len()) {
                return Err(Error::Limit);
            }
            let pos = w.start(b"idat");
            let original = idat.unwrap_or_default();
            let mut start = 0;
            for hole in skip {
                w.0.extend_from_slice(&original[start..hole.start]);
                start = hole.end;
            }
            w.0.extend_from_slice(&original[start..]);
            for bytes in appended {
                w.0.extend_from_slice(bytes);
            }
            w.end(pos);
        }
        w.end(meta);
        // Brand and property edits retain the original suffix verbatim.
        // Only item-data edits can reclaim padding from previous edits.
        let reuse =
            !self.additions.is_empty() || !self.replacements.is_empty() || removed.is_some();
        let (prefix, shift) = align(&mut w, file, true, reuse, limit)?;
        for (pos, offset) in positions {
            w.patch(pos, offset + shift);
        }
        copy_suffix(w, file, prefix, shift)
    }

    /// Change only the file type of a movie with no item directory.
    pub fn rebrand_movie(file: &[u8], ty: FileType<'_>, limit: usize) -> Result<Vec<u8>> {
        if unique(file, b"meta")?.is_some() || unique(file, b"moov")?.is_none() {
            return Err(Error::Unsupported("movie directory"));
        }
        let mut w = Writer(Vec::new());
        ty.write_to(&mut w.0).map_err(|_| Error::Limit)?;
        let (prefix, shift) = align(&mut w, file, false, false, limit.min(super::MAX_ITEM_BYTES))?;
        copy_suffix(w, file, prefix, shift)
    }
}

// A uniform translation preserves trun offsets, implicit fragment bases,
// sidx distances and all inter-box gaps. A non-leading meta is retired as
// padding, never copied with its old contents.
fn align(
    w: &mut Writer,
    file: &[u8],
    cover: bool,
    reuse: bool,
    limit: usize,
) -> Result<(usize, usize)> {
    let mut boxes = Boxes::new(file);
    let first = boxes.next().ok_or(Error::Missing("ftyp"))??;
    if &first.kind != b"ftyp" {
        return Err(Error::Invalid("file type"));
    }
    let mut prefix = first.payload_offset + first.payload.len();
    if cover {
        if let Some(next) = boxes.next() {
            let b = next?;
            if &b.kind == b"meta" {
                prefix = b.payload_offset + b.payload.len();
                // Reuse padding left by an earlier deletion before shifting
                // the media again. Never consume a nonempty vendor payload
                // or any box inside the translated movie/fragment suffix.
                while reuse && w.0.len() > prefix {
                    let Some(b) = boxes.next() else { break };
                    let b = b?;
                    if &b.kind != b"free" || b.payload.iter().any(|&v| v != 0) {
                        break;
                    }
                    prefix = b.payload_offset + b.payload.len();
                }
            }
        }
    }
    if w.0.len() < prefix {
        let n = (prefix - w.0.len()).max(8);
        if n > limit.saturating_sub(w.0.len()) {
            return Err(Error::Limit);
        }
        let p = w.start(b"free");
        w.0.resize(p + n, 0);
        w.end(p);
    }
    let shift = w.0.len() - prefix;
    if file.len().saturating_add(shift) > limit {
        return Err(Error::Limit);
    }
    w.0.try_reserve_exact(file.len() - prefix)
        .map_err(|_| Error::Limit)?;
    Ok((prefix, shift))
}

fn copy_suffix(mut w: Writer, file: &[u8], prefix: usize, shift: usize) -> Result<Vec<u8>> {
    let start = w.0.len();
    w.0.extend_from_slice(&file[prefix..]);
    relocate(&mut w.0[start..], shift, *b"root", file.len())?;
    Ok(w.0)
}

fn adjust(field: &mut [u8], shift: usize, size: usize) -> Result<()> {
    let old = Reader(field).uint(field.len())?;
    if old > size {
        return Err(Error::Invalid("movie offset"));
    }
    let n = u32::try_from(old.checked_add(shift).ok_or(Error::Limit)?).map_err(|_| Error::Limit)?;
    match field.len() {
        4 => field.copy_from_slice(&n.to_be_bytes()),
        8 => field.copy_from_slice(&u64::from(n).to_be_bytes()),
        _ => return Err(Error::Invalid("offset size")),
    }
    Ok(())
}

fn relocate(mut data: &mut [u8], shift: usize, parent: [u8; 4], size: usize) -> Result<()> {
    // Descend only along known container edges. Opaque sample entries and
    // the compressed payload of every mdat are never interpreted as boxes.
    for _ in 0..=super::MAX_ITEMS {
        if data.is_empty() {
            return Ok(());
        }
        let b = Boxes::new(data).next().ok_or(Error::Truncated)??;
        let tag = b.kind;
        let from = b.payload_offset;
        let end = from + b.payload.len();
        let (part, tail) = data.split_at_mut(end);
        let payload = &mut part[from..];
        match (&parent, &tag) {
            (b"root", b"meta") => {
                payload.fill(0);
                part[4..8].copy_from_slice(b"free");
            }
            (b"root", b"moov" | b"moof" | b"mfra")
            | (b"moov", b"trak")
            | (b"trak", b"mdia")
            | (b"mdia", b"minf")
            | (b"minf", b"stbl")
            | (b"moof", b"traf") => {
                relocate(payload, shift, tag, size)?;
            }
            (b"stbl", b"co64" | b"stco" | b"saio") => {
                let mut r = Reader(payload);
                let aux = tag == *b"saio";
                let (version, flags) = r.full(u8::from(aux), usize::from(aux))?;
                if flags & 1 != 0 {
                    r.take(8)?;
                }
                let width = if tag == *b"co64" || version == 1 {
                    8
                } else {
                    4
                };
                let count = r.uint(4)?;
                if count.checked_mul(width) != Some(r.0.len()) {
                    return Err(Error::Invalid("offset count"));
                }
                let start = payload.len() - r.0.len();
                for p in payload[start..].chunks_exact_mut(width) {
                    adjust(p, shift, size)?;
                }
            }
            (b"traf", b"tfhd") => {
                if payload.get(3).ok_or(Error::Truncated)? & 1 != 0 {
                    adjust(payload.get_mut(8..16).ok_or(Error::Truncated)?, shift, size)?;
                }
            }
            (b"mfra", b"tfra") => {
                let mut r = Reader(payload);
                let (version, _) = r.full(1, 0)?;
                let width = if version == 0 { 4 } else { 8 };
                r.take(4)?;
                let flags = r.uint(4)?;
                let count = r.uint(4)?;
                let stride = 2 * width + 3 + (flags & 3) + ((flags >> 2) & 3) + ((flags >> 4) & 3);
                if count.checked_mul(stride) != Some(r.0.len()) {
                    return Err(Error::Invalid("tfra entries"));
                }
                for entry in payload[16..].chunks_exact_mut(stride) {
                    adjust(&mut entry[width..2 * width], shift, size)?;
                }
            }
            _ => {}
        }
        data = tail;
    }
    Err(Error::Limit)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn shifted(parent: [u8; 4], kind: &[u8; 4], words: &[u32], expected: &[u32]) {
        let mut w = Writer(Vec::new());
        let p = w.start(kind);
        for &x in words {
            w.u32(x)
        }
        w.end(p);
        relocate(&mut w.0, 53, parent, 1024).unwrap();
        assert_eq!(
            w.0[8..],
            expected
                .iter()
                .flat_map(|n| n.to_be_bytes())
                .collect::<Vec<u8>>()
        );
    }

    #[test]
    fn absolute_media_offsets_move_but_relative_offsets_do_not() {
        shifted(*b"stbl", b"stco", &[0, 2, 124, 560], &[0, 2, 177, 613]);
        shifted(*b"stbl", b"co64", &[0, 1, 0, 710], &[0, 1, 0, 763]);
        shifted(
            *b"stbl",
            b"saio",
            &[0x01000001, 13, 99, 1, 0, 710],
            &[0x01000001, 13, 99, 1, 0, 763],
        );
        shifted(*b"traf", b"saio", &[0, 1, 710], &[0, 1, 710]);
        shifted(*b"traf", b"tfhd", &[1, 7, 0, 112], &[1, 7, 0, 165]);
        shifted(*b"traf", b"trun", &[1, 3, 70], &[1, 3, 70]);
        shifted(
            *b"mfra",
            b"tfra",
            &[0, 7, 1, 1, 300, 710, 0x01010001],
            &[0, 7, 1, 1, 300, 763, 0x01010001],
        );
    }

    #[test]
    fn reject_invalid_absolute_offsets_and_counts() {
        for tail in [[0, 1, 1025], [0, 2, 11], [0, u32::MAX, 0]] {
            let mut w = Writer(Vec::new());
            let p = w.start(b"stco");
            for x in tail {
                w.u32(x)
            }
            w.end(p);
            assert!(relocate(&mut w.0, 1, *b"stbl", 1024).is_err());
        }
        assert!(adjust(&mut u32::MAX.to_be_bytes(), 1, usize::MAX).is_err());
    }
}

#[test]
fn compact_only_unaliased_parts_of_idat() {
    let mut items = vec![
        Entry {
            id: 1,
            local: true,
            ranges: vec![(9, 4), (2, 6), (1, 4), (9, 4), (3, 2)],
        },
        Entry {
            id: 2,
            local: true,
            ranges: vec![(11, 3), (2, 2), (6, 4), (2, 1)],
        },
        Entry {
            id: 3,
            local: false,
            ranges: vec![(2, 8)],
        },
    ];
    assert!(detach(&mut items, 9).is_empty());
    assert_eq!(detach(&mut items, 1), [1..2, 4..6, 10..11]);
    assert_eq!(items[0].ranges, [(7, 3), (1, 2), (3, 4), (1, 1)]);
    assert_eq!(items[1].ranges, [(2, 8)]);
}
