// SPDX-License-Identifier: LGPL-3.0-or-later
//! Walk the ISO BMFF tables in lockstep. Validation and materialisation use
//! the same parser so the sequential API does not accept a weaker format.
use super::{
    Error, MAX_PACKET, MAX_SAMPLES, Range, Reader, Result, SequenceMovie, SequenceSample, entries,
    full, table_optional, table_required,
};

/// Physical samples in decode order, borrowing the immutable input file.
/// Ordinary monotone tracks without composition offsets need fixed space.
/// Simple fragments share their run table. Reordered, hybrid and other
/// complex tracks can use a materialized sample index.
pub struct SequenceSamples<'a> {
    source: Source<'a>,
}

enum Source<'a> {
    Fragments(super::movie::FragmentSamples<'a>),
    Table(Flat<'a, 'a>),
    Indexed(std::vec::IntoIter<SequenceSample<'a>>),
}

impl<'a> Iterator for SequenceSamples<'a> {
    type Item = SequenceSample<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        match &mut self.source {
            Source::Table(t) if t.remaining != 0 => {
                // The entire immutable table was checked when opening the
                // iterator. Only the mdat lookup is skipped on this pass.
                Some(t.step(None).expect("validated sample table"))
            }
            Source::Table(_) => None,
            Source::Fragments(i) => i.next(),
            Source::Indexed(i) => i.next(),
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let n = match &self.source {
            Source::Table(t) => t.remaining,
            Source::Fragments(i) => i.len(),
            Source::Indexed(i) => i.len(),
        };
        (n, Some(n))
    }
}
impl ExactSizeIterator for SequenceSamples<'_> {}
impl std::iter::FusedIterator for SequenceSamples<'_> {}

/// Read only chunk boundaries from an already validated sample table.
/// No second sample vector is needed to attach codec configuration.
pub(super) fn flat_starts(
    file: &[u8],
    table: &[u8],
    descriptions: usize,
    out: &mut Vec<usize>,
) -> Result<usize> {
    let mut f = Flat::new(file, table, descriptions)?;
    out.try_reserve_exact(f.chunks).map_err(|_| Error::Limit)?;
    while f.remaining != 0 {
        f.begin_chunk(None)?;
        out.push(f.count - f.remaining);
        f.remaining = f
            .remaining
            .checked_sub(f.in_chunk)
            .ok_or(Error::Invalid("sample count"))?;
    }
    if f.chunk != f.chunks || !f.runs.0.is_empty() {
        return Err(Error::Invalid("sample count"));
    }
    Ok(f.count)
}

impl<'a> SequenceMovie<'a> {
    /// Validate the whole track before returning its first packet. This
    /// preserves the errors and physical order of [Self::samples] without
    /// retaining one in-memory record per ordinary audio or metadata sample.
    pub fn sample_iter(&self, id: u32) -> Result<SequenceSamples<'a>> {
        let t = self.track(id).ok_or(Error::Missing("track ID"))?;
        t.local()?;
        if let Some(i) = t.forward(self.file) {
            return Ok(SequenceSamples {
                source: Source::Fragments(i),
            });
        }
        if !self.is_fragmented()
            && table_optional(t.table, b"ctts")?.is_none()
            && table_optional(t.table, b"cslg")?.is_none()
        {
            let open = || Flat::new(self.file, t.table, t.descriptions().len());
            let mut cursor = open()?;
            while cursor.remaining != 0 {
                cursor.step(Some(&self.media))?;
                if cursor.unordered {
                    break;
                }
            }
            if !cursor.unordered {
                cursor.finish()?;
                if cursor.dts != t.duration {
                    return Err(Error::Invalid("media duration or sample count"));
                }
                return Ok(SequenceSamples {
                    source: Source::Table(open()?),
                });
            }
        }
        Ok(SequenceSamples {
            source: Source::Indexed(self.samples(id)?.into_iter()),
        })
    }
}

impl<'a> SequenceSamples<'a> {
    pub(crate) fn indexed(&self) -> Option<&[SequenceSample<'a>]> {
        match &self.source {
            Source::Indexed(i) => Some(i.as_slice()),
            _ => None,
        }
    }

    /// Snapshot a cheap table walk. Do not clone a materialized index.
    pub(crate) fn replay(&self) -> Option<Self> {
        match &self.source {
            Source::Table(t) => Some(Self {
                source: Source::Table(t.clone()),
            }),
            Source::Fragments(i) => Some(Self {
                source: Source::Fragments(i.clone()),
            }),
            Source::Indexed(_) => None,
        }
    }
}

#[derive(Clone)]
struct Flat<'a, 'b> {
    file: &'a [u8],
    sizes: Reader<'b>,
    fixed: usize,
    count: usize,
    remaining: usize,
    offsets: Reader<'b>,
    offset_size: usize,
    chunks: usize,
    descriptions: usize,
    runs: Reader<'b>,
    chunk: usize,
    next_run: usize,
    per_chunk: usize,
    in_chunk: usize,
    description: u32,
    pos: usize,
    end: usize,
    unordered: bool,
    sync: Option<Reader<'b>>,
    next_sync: usize,
    times: Reader<'b>,
    in_run: usize,
    delta: u32,
    dts: u64,
}

impl<'a, 'b> Flat<'a, 'b> {
    fn new(file: &'a [u8], table: &'b [u8], descriptions: usize) -> Result<Self> {
        let mut sizes = full(table_required(table, b"stsz")?)?;
        let fixed = sizes.uint(4)?;
        let count = sizes.uint(4)?;
        if count > MAX_SAMPLES || count > file.len() {
            return Err(Error::Limit);
        }
        if count == 0 || sizes.0.len() != if fixed == 0 { count * 4 } else { 0 } {
            return Err(Error::Invalid("sample sizes"));
        }
        let (offsets, offset_size) = match (
            table_optional(table, b"stco")?,
            table_optional(table, b"co64")?,
        ) {
            (Some(data), None) => (data, 4),
            (None, Some(data)) => (data, 8),
            _ => return Err(Error::Invalid("chunk offset table")),
        };
        let offsets = entries(offsets, offset_size)?;
        let chunks = offsets.0.len() / offset_size;
        let mut runs = entries(table_required(table, b"stsc")?, 12)?;
        if chunks == 0 || chunks > count || runs.uint(4)? != 1 {
            return Err(Error::Invalid("first chunk"));
        }
        let sync = table_optional(table, b"stss")?
            .map(|data| entries(data, 4))
            .transpose()?;
        let mut cursor = Self {
            file,
            sizes,
            fixed,
            count,
            remaining: count,
            offsets,
            offset_size,
            chunks,
            descriptions,
            runs,
            chunk: 0,
            next_run: 1,
            per_chunk: 0,
            in_chunk: 0,
            description: 0,
            pos: 0,
            end: file.len(),
            unordered: false,
            sync,
            next_sync: 0,
            times: entries(table_required(table, b"stts")?, 8)?,
            in_run: 0,
            delta: 0,
            dts: 0,
        };
        cursor.advance_sync()?;
        if cursor.sync.is_some() && cursor.next_sync != 1 {
            return Err(Error::Unsupported("non-sync start"));
        }
        Ok(cursor)
    }

    fn advance_sync(&mut self) -> Result<()> {
        if let Some(numbers) = &mut self.sync {
            if !numbers.0.is_empty() {
                let n = numbers.uint(4)?;
                if n <= self.next_sync || n > self.count {
                    return Err(Error::Invalid("sync sample index"));
                }
                self.next_sync = n;
            }
        }
        Ok(())
    }

    fn begin_chunk(&mut self, media: Option<&[Range<usize>]>) -> Result<()> {
        self.chunk += 1;
        if self.chunk > self.chunks {
            return Err(Error::Invalid("sample count"));
        }
        while self.chunk == self.next_run {
            let per = self.runs.uint(4)?;
            let desc = self.runs.uint(4)?;
            self.next_run = if self.runs.0.is_empty() {
                self.chunks + 1
            } else {
                self.runs.uint(4)?
            };
            // Same first_chunk means an empty run. libheif uses the last
            // entry at that position, including for duplicate first chunks.
            if self.next_run == self.chunk {
                continue;
            }
            if !(1..=self.descriptions).contains(&desc)
                || per == 0
                || self.next_run < self.chunk
                || self.next_run > self.chunks + 1
                || per > self.remaining / (self.next_run - self.chunk)
            {
                return Err(Error::Invalid("sample to chunk mapping"));
            }
            self.per_chunk = per;
            self.description = desc as u32;
        }
        self.in_chunk = self.per_chunk;
        let start = self.offsets.uint(self.offset_size)?;
        self.unordered |= start < self.pos;
        self.pos = start;
        if let Some(media) = media {
            let pos = media.partition_point(|m| m.end <= start);
            self.end = media
                .get(pos)
                .filter(|m| m.contains(&start))
                .ok_or(Error::Invalid("chunk outside mdat"))?
                .end;
        }
        Ok(())
    }

    fn step(&mut self, media: Option<&[Range<usize>]>) -> Result<SequenceSample<'a>> {
        if self.in_chunk == 0 {
            self.begin_chunk(media)?;
        }
        let len = if self.fixed == 0 {
            self.sizes.uint(4)?
        } else {
            self.fixed
        };
        if len > MAX_PACKET {
            return Err(Error::Limit);
        }
        if len == 0 || len > self.end - self.pos {
            return Err(Error::Invalid("sample extent"));
        }
        if self.in_run == 0 {
            if self.times.0.is_empty() {
                return Err(Error::Invalid("media duration or sample count"));
            }
            self.in_run = self.times.uint(4)?;
            self.delta = self.times.uint(4)? as u32;
            if self.in_run == 0 || self.delta == 0 || self.in_run > self.remaining {
                return Err(Error::Invalid("time to sample"));
            }
        }
        let is_sync = self.sync.is_none() || self.next_sync == self.count - self.remaining + 1;
        if is_sync {
            self.advance_sync()?;
        }
        let sample = SequenceSample {
            bytes: &self.file[self.pos..self.pos + len],
            dts: self.dts,
            decode_duration: self.delta,
            pts: self.dts,
            duration: self.delta,
            is_sync,
            description_index: self.description,
        };
        self.pos += len;
        self.dts += u64::from(self.delta);
        self.remaining -= 1;
        self.in_chunk -= 1;
        self.in_run -= 1;
        Ok(sample)
    }

    fn finish(&self) -> Result<()> {
        if self.chunk != self.chunks || self.in_chunk != 0 || !self.runs.0.is_empty() {
            return Err(Error::Invalid("sample count"));
        }
        if !self.times.0.is_empty() || self.in_run != 0 {
            return Err(Error::Invalid("time to sample"));
        }
        Ok(())
    }
}

pub(super) fn index_with_chunks<'a>(
    file: &'a [u8],
    media: &[Range<usize>],
    table: &[u8],
    descriptions: usize,
    mut chunk: impl FnMut(usize),
) -> Result<Vec<SequenceSample<'a>>> {
    let mut cursor = Flat::new(file, table, descriptions)?;
    let mut samples = Vec::new();
    samples
        .try_reserve_exact(cursor.count)
        .map_err(|_| Error::Limit)?;
    while cursor.remaining != 0 {
        if cursor.in_chunk == 0 {
            chunk(samples.len());
        }
        samples.push(cursor.step(Some(media))?);
    }
    cursor.finish()?;
    if cursor.unordered {
        // Only non-monotone chunks require an additional overlap check.
        // A track is limited to one million samples, so u32 indices suffice.
        let mut order = Vec::new();
        order
            .try_reserve_exact(cursor.count)
            .map_err(|_| Error::Limit)?;
        order.extend(0..cursor.count as u32);
        order.sort_unstable_by_key(|&i| samples[i as usize].bytes.as_ptr());
        for pair in order.windows(2) {
            if samples[pair[0] as usize].bytes.as_ptr_range().end
                > samples[pair[1] as usize].bytes.as_ptr()
            {
                return Err(Error::Invalid("overlapping chunks"));
            }
        }
    }
    Ok(samples)
}
