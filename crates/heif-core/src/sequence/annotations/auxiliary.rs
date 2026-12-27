// SPDX-License-Identifier: LGPL-3.0-or-later
//! One auxiliary address space per stbl or traf. saio has either one
//! contiguous span or one offset for each chunk (trun in a fragment).
use super::{Error, Key, MAX_CELLS, MAX_PACKET, Reader, Result, streams};
use std::ops::Range;

#[derive(Debug)]
pub(in crate::sequence) struct Section<'a> {
    pub table: &'a [u8],
    pub first: usize,
    pub count: usize,
    pub base: usize,
    pub chunks: Vec<usize>,
}

pub(in crate::sequence) struct Layout<'a> {
    pub key: Key,
    fixed: usize,
    sizes: &'a [u8],
    count: usize,
    width: usize,
    offsets: Reader<'a>,
    base: usize,
}

impl<'a> Section<'a> {
    pub fn layouts(&self) -> Result<Vec<Layout<'a>>> {
        let pairs = streams(self.table)?;
        if pairs.len() * self.count > MAX_CELLS {
            return Err(Error::Limit);
        }
        let mut out = Vec::with_capacity(pairs.len());
        for (key, pair) in pairs {
            let mut sizes = Reader(pair.sizes.ok_or(Error::Missing("saiz"))?);
            let fixed = sizes.uint(1)?;
            let count = sizes.uint(4)?;
            if count > self.count || sizes.0.len() != if fixed == 0 { count } else { 0 } {
                return Err(Error::Invalid("saiz count"));
            }
            let mut offsets = Reader(pair.offsets.ok_or(Error::Missing("saio"))?);
            let num = offsets.uint(4)?;
            if num != 1 && num != self.chunks.len() && !(num == 0 && count == 0) {
                return Err(Error::Invalid("saio count"));
            }
            let width = if pair.wide { 8 } else { 4 };
            if offsets.0.len() != num * width {
                return Err(Error::Invalid("saio offsets"));
            }
            out.push(Layout {
                key,
                fixed,
                sizes: sizes.0,
                count,
                width,
                offsets,
                base: self.base,
            });
        }
        Ok(out)
    }

    pub fn validate(
        &self,
        media: &[Range<usize>],
        mut extent: impl FnMut(Range<usize>) -> Result<()>,
    ) -> Result<()> {
        let mut budget = MAX_PACKET;
        for layout in self.layouts()? {
            if matches!(&layout.key.0, b"cenc" | b"cbc1" | b"cens" | b"cbcs") {
                return Err(Error::Unsupported("encrypted sample auxiliary data"));
            }
            layout.validate(media, &self.chunks, &mut budget, &mut extent)?;
        }
        Ok(())
    }
}

impl Layout<'_> {
    pub fn size(&self, index: usize) -> usize {
        if index >= self.count {
            0
        } else if self.fixed != 0 {
            self.fixed
        } else {
            self.sizes[index] as usize
        }
    }

    // Check and account once per nonempty span, not once per sample.
    pub fn validate(
        &self,
        media: &[Range<usize>],
        chunks: &[usize],
        budget: &mut usize,
        mut extent: impl FnMut(Range<usize>) -> Result<()>,
    ) -> Result<()> {
        let mut offsets = self.offsets.clone();
        let num = offsets.0.len() / self.width;
        for i in 0..num {
            let offset = offsets.uint(self.width)?;
            let first = if num == 1 { 0 } else { chunks[i] };
            let end = if i + 1 == num {
                self.count
            } else {
                chunks[i + 1].min(self.count)
            };
            let bytes: usize = (first..end).map(|s| self.size(s)).sum();
            if bytes == 0 {
                continue;
            }
            *budget = budget.checked_sub(bytes).ok_or(Error::Limit)?;
            let start = self.base.checked_add(offset).ok_or(Error::Limit)?;
            let end = start.checked_add(bytes).ok_or(Error::Limit)?;
            let j = media.partition_point(|m| m.end <= start);
            if !media
                .get(j)
                .is_some_and(|m| m.start <= start && end <= m.end)
            {
                return Err(Error::Invalid("auxiliary extent outside mdat"));
            }
            extent(start..end)?;
        }
        Ok(())
    }

    /// Iterate only after validate(). Each stream has its own cursor.
    pub fn packet<'a>(
        &self,
        file: &'a [u8],
        chunks: &[usize],
        cursor: &mut Cursor,
        index: usize,
    ) -> Result<&'a [u8]> {
        if index >= self.count {
            return Ok(&[]);
        }
        let at = cursor.chunk * self.width;
        if at < self.offsets.0.len() && chunks.get(cursor.chunk) == Some(&index) {
            cursor.offset = Reader(&self.offsets.0[at..]).uint(self.width)?;
            cursor.chunk += 1;
        }
        let size = self.size(index);
        if size == 0 {
            return Ok(&[]);
        }
        let pos = self.base.checked_add(cursor.offset).ok_or(Error::Limit)?;
        cursor.offset += size;
        Ok(&file[pos..pos + size])
    }
}

#[derive(Default)]
pub(in crate::sequence) struct Cursor {
    chunk: usize,
    offset: usize,
}
