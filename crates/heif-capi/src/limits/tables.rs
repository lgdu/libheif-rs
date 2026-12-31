// SPDX-License-Identifier: LGPL-3.0-or-later
//! Logical parse-time charges for libheif 1.23.7 table layouts.
use super::{Boxes, EXCEEDED, Error, INVALID, Limits, exceeds};

fn count(data: &[u8], start: usize, width: usize) -> u64 {
    let mut bytes = [0; 4];
    if let Some(src) = data.get(start..start + width) {
        bytes[4 - width..].copy_from_slice(src);
    }
    u64::from(u32::from_be_bytes(bytes))
}

impl Limits {
    // Inspect declared counts without allocating tables. Syntax and
    // truncation diagnostics remain the responsibility of the real parser.
    pub(super) fn containers(&self, data: &[u8], parent: [u8; 4], depth: u8) -> Result<u64, Error> {
        let mut total = 0u64;
        let mut add = |charge| -> Result<(), Error> {
            total = total.checked_add(charge).ok_or(EXCEEDED)?;
            if exceeds(total, self.max_total_memory) {
                return Err(EXCEEDED);
            }
            Ok(())
        };
        if depth > 16 {
            return Err(EXCEEDED);
        }
        for (index, entry) in Boxes::new(data).map_while(Result::ok).enumerate() {
            let b = entry.payload;
            let version = b.first().copied().unwrap_or(0);
            // For an unspecified count Box::read_children tests the number
            // already appended before appending the next child.
            if depth != 0 && exceeds(index as u64, self.max_children_per_box) {
                return Err(EXCEEDED);
            }
            if &parent == b"grpl" {
                if crate::auxiliary::entity_group_type(&entry.kind)
                    && exceeds(count(b, 8, 4), self.max_size_entity_group)
                {
                    return Err(INVALID);
                }
                continue;
            }
            let (n, limit) = match &entry.kind {
                b"ftyp" => (
                    b.len().saturating_sub(8) as u64 / 4,
                    self.max_number_of_file_brands,
                ),
                b"iref" => {
                    let offset = if version == 0 { 2 } else { 4 };
                    for (index, entry) in Boxes::new(b.get(4..).unwrap_or_default())
                        .map_while(Result::ok)
                        .enumerate()
                    {
                        if exceeds(index as u64 + 1, self.max_items)
                            || exceeds(count(entry.payload, offset, 2), self.max_items)
                        {
                            return Err(INVALID);
                        }
                    }
                    continue;
                }
                b"meta" => {
                    if let Some(children) = b.get(4..) {
                        add(self.containers(children, entry.kind, depth + 1)?)?;
                    }
                    continue;
                }
                b"j2kH" | b"iprp" | b"ipco" | b"grpl" | b"moov" | b"trak" | b"mdia" | b"minf"
                | b"stbl" | b"moof" | b"traf" | b"mvex" => {
                    add(self.containers(b, entry.kind, depth + 1)?)?;
                    continue;
                }
                b"iloc" => (count(b, 6, if version < 2 { 2 } else { 4 }), self.max_items),
                b"iinf" => (
                    count(b, 4, if version == 0 { 2 } else { 4 }),
                    self.max_items,
                ),
                b"ipma" if exceeds(count(b, 4, 4), self.max_items) => return Err(INVALID),
                b"colr"
                    if matches!(b.get(..4), Some(b"prof" | b"rICC"))
                        && exceeds((b.len() - 4) as u64, self.max_color_profile_size) =>
                {
                    return Err(INVALID);
                }
                b"stsd" => {
                    let n = count(b, 4, 4);
                    if exceeds(n, self.max_sample_description_box_entries) {
                        return Err(EXCEEDED);
                    }
                    // ISO BMFF VisualSampleEntry has 78 bytes before its
                    // child properties. Do not inspect arbitrary codec data.
                    for desc in Boxes::new(b.get(8..).unwrap_or_default())
                        .map_while(Result::ok)
                        .take(n as usize)
                    {
                        if matches!(
                            &desc.kind,
                            b"av01"
                                | b"hvc1"
                                | b"hev1"
                                | b"avc1"
                                | b"avc3"
                                | b"vvc1"
                                | b"mjpg"
                                | b"mjp2"
                                | b"uncv"
                        ) {
                            if let Some(children) = desc.payload.get(78..) {
                                add(self.containers(children, desc.kind, depth + 1)?)?;
                            }
                        }
                    }
                    continue;
                }
                _ => {
                    add(self.storage(entry.kind, b)?)?;
                    continue;
                }
            };
            if exceeds(n, limit) {
                return Err(EXCEEDED);
            }
        }
        Ok(total)
    }
}

impl Limits {
    fn block(&self, entries: u64, stride: u64) -> Result<u64, Error> {
        let size = entries.checked_mul(stride).ok_or(EXCEEDED)?;
        if exceeds(size, self.max_memory_block_size) {
            return Err(EXCEEDED);
        }
        Ok(size)
    }

    // Counts use the upstream in-memory record sizes on LP64, not the
    // serialized widths. Each allocation must also fit the block limit.
    fn storage(&self, kind: [u8; 4], b: &[u8]) -> Result<u64, Error> {
        let version = b.first().copied().unwrap_or(0);
        let word = |offset| count(b, offset, 4);
        let samples = |n| {
            if exceeds(n, self.max_sequence_frames) {
                Err(EXCEEDED)
            } else {
                Ok(n)
            }
        };
        let at = if word(0) & 1 != 0 { 12 } else { 4 };
        match &kind {
            b"stts" | b"ctts" => {
                let entries = samples(word(4))?;
                let size = self.block(entries, if &kind == b"stts" { 12 } else { 8 })?;
                let mut total = 0u64;
                for run in b
                    .get(8..)
                    .unwrap_or_default()
                    .chunks_exact(8)
                    .take(entries as usize)
                {
                    total += count(run, 0, 4);
                    samples(total)?;
                    if total > u64::from(u32::MAX) {
                        return Err(EXCEEDED);
                    }
                }
                Ok(size)
            }
            b"stco" | b"stsc" => {
                // libheif reports Invalid_input/Unspecified on these two
                // frame-count checks, but allocation failures stay 6/1000.
                let entries = word(4);
                if exceeds(entries, self.max_sequence_frames) {
                    return Err(crate::Failure::Invalid.into());
                }
                if &kind == b"stco" {
                    return self.block(entries, 4);
                }
                let size = self.block(entries, 12)?;
                for run in b
                    .get(8..)
                    .unwrap_or_default()
                    .chunks_exact(12)
                    .take(entries as usize)
                {
                    if exceeds(count(run, 4, 4), self.max_sequence_frames) {
                        return Err(crate::Failure::Invalid.into());
                    }
                }
                Ok(size)
            }
            b"stsz" => {
                let n = samples(word(8))?;
                let sizes = if word(4) == 0 { self.block(n, 4)? } else { 0 };
                // SampleFileRange per physical sample and a single
                // SampleTiming timeline, also when the movie loops.
                Ok(sizes + self.block(n, 16)? + self.block(n, 48)?)
            }
            b"stss" => self.block(word(4), 4),
            b"saio" => self.block(samples(word(at))?, 8),
            b"saiz" => {
                let n = samples(word(at + 1))?;
                if b.get(at) == Some(&0) {
                    self.block(n, 1)
                } else {
                    Ok(0)
                }
            }
            b"sdtp" => self.block(samples(b.len().saturating_sub(4) as u64)?, 1),
            b"sbgp" => self.block(word(if version == 1 { 12 } else { 8 }), 8),
            b"sgpd" if b.get(4..8) == Some(b"refs") => {
                let n = word(if version == 0 { 8 } else { 12 });
                if exceeds(n, self.max_sample_group_description_box_entries) {
                    return Err(EXCEEDED);
                }
                self.block(
                    n,
                    if cfg!(target_pointer_width = "64") {
                        24
                    } else {
                        12
                    },
                )
            }
            _ => self.properties(kind, b),
        }
    }

    fn properties(&self, kind: [u8; 4], b: &[u8]) -> Result<u64, Error> {
        const GIMI_ID: &[u8; 16] = &[
            0x9d, 0xb9, 0xdd, 0x6e, 0x37, 0x3c, 0x5a, 0x4e, 0x81, 0x10, 0x21, 0xfc, 0x83, 0xa9,
            0x11, 0xfd,
        ];
        let components = |n| {
            if exceeds(n, self.max_components) {
                return Err(INVALID);
            }
            Ok(n)
        };
        let pattern = |b: &[u8]| {
            let pixels = count(b, 0, 2) * count(b, 2, 2);
            if exceeds(pixels, self.max_bayer_pattern_pixels) {
                return Err(INVALID);
            }
            Ok(0)
        };
        // Return a slice after the component IDs without allocating them.
        let after = |offset, stride| -> Result<&[u8], Error> {
            let n = components(count(b, offset, 4))?;
            let len = usize::try_from(n * stride).map_err(|_| EXCEEDED)?;
            Ok(b.get(offset + 4..)
                .and_then(|v| v.get(len..))
                .unwrap_or_default())
        };
        match &kind {
            b"cdef" => {
                components(count(b, 0, 2))?;
            }
            b"cmpd" => {
                components(count(b, 0, 4))?;
            }
            b"uuid" if b.starts_with(GIMI_ID) => {
                components(count(b, 16, 4))?;
            }
            _ if b.first() != Some(&0) => {}
            b"uncC" => {
                let fields = after(8, 5)?;
                if self.version >= 4
                    && exceeds(count(fields, 4, 4), self.max_iso23001_17_pixel_size_bytes)
                {
                    return Err(EXCEEDED);
                }
                let cols = count(fields, 16, 4);
                let rows = count(fields, 20, 4);
                if cols == u64::from(u32::MAX) || rows == u64::from(u32::MAX) {
                    return Err(crate::error(
                        4,
                        2006,
                        c"Unsupported uncompressed tile count",
                    ));
                }
                if exceeds((cols + 1) * (rows + 1), self.max_number_of_tiles) {
                    return Err(EXCEEDED);
                }
            }
            b"cpat" => return pattern(b.get(4..).unwrap_or_default()),
            b"splz" => return pattern(after(4, 4)?),
            b"sbpm" => {
                let fields = after(4, 4)?;
                let entries = count(fields, 1, 4) + count(fields, 5, 4) + count(fields, 9, 4);
                if exceeds(entries, self.max_bad_pixels) {
                    return Err(INVALID);
                }
            }
            b"snuc" => {
                let fields = after(4, 4)?;
                let pixels = count(fields, 1, 4) * count(fields, 5, 4);
                if exceeds(pixels, self.max_image_size_pixels) {
                    return Err(INVALID);
                }
                return self.block(pixels, 8);
            }
            _ => {}
        }
        Ok(0)
    }
}
