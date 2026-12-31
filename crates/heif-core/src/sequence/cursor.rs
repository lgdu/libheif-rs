// SPDX-License-Identifier: LGPL-3.0-or-later
//! Walk the ISO BMFF tables in lockstep. Validation and materialisation use
//! the same parser so the sequential API does not accept a weaker format.
use super::{
    Error, MAX_PACKET, MAX_SAMPLES, Range, Reader, Result, SequenceMovie, SequenceSample, entries,
    full, table_optional, table_required,
};

mod reader;
pub use reader::{PacketData, PacketSource, ReaderPacketIndex};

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
    /// Raw, untimed records of a flat metadata track, such as GoPro fdsc.
    /// Every stts delta must be zero. No timestamps are inferred from
    /// neighbouring video frames or the declared media duration.
    pub fn untimed_metadata(&self, id: u32) -> Result<DecodePackets<'a>> {
        let track = self.track(id).ok_or(Error::Missing("track ID"))?;
        if self.is_fragmented()
            || &track.handler != b"meta"
            || track.descriptions().len() != 1
            || table_optional(track.table, b"ctts")?.is_some()
            || table_optional(track.table, b"cslg")?.is_some()
            || super::optional(track.trak, b"edts")?.is_some()
        {
            return Err(Error::Unsupported("untimed metadata layout"));
        }
        track.local()?;
        let open = || -> Result<_> {
            let mut cursor = Flat::new(self.file, track.table, 1)?;
            cursor.untimed = true;
            Ok(cursor)
        };
        let mut cursor = open()?;
        while cursor.remaining != 0 {
            cursor.next_extent(Some(&self.media))?;
            if cursor.unordered {
                return Err(Error::Unsupported("nonlinear untimed metadata"));
            }
        }
        cursor.finish()?;
        Ok(DecodePackets(SequenceSamples {
            source: Source::Table(open()?),
        }))
    }

    /// Validate the whole track before returning its first packet. This
    /// preserves the errors and physical order of [Self::samples] without
    /// retaining one in-memory record per ordinary audio or metadata sample.
    pub fn sample_iter(&self, id: u32) -> Result<SequenceSamples<'a>> {
        let t = self.track(id).ok_or(Error::Missing("track ID"))?;
        t.local()?;
        if t.shared_metadata {
            // parse_for_libheif validated the complete immutable table and
            // checked local containment before setting this flag.
            return Ok(SequenceSamples {
                source: Source::Table(Flat::new(self.file, t.table, t.descriptions().len())?),
            });
        }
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
    untimed: bool,
    dts: u64,
}

impl<'a, 'b> Flat<'a, 'b> {
    fn new(file: &'a [u8], table: &'b [u8], descriptions: usize) -> Result<Self> {
        Self::with_extent(file, file.len(), table, descriptions)
    }

    fn with_extent(
        file: &'a [u8],
        end: usize,
        table: &'b [u8],
        descriptions: usize,
    ) -> Result<Self> {
        let mut sizes = full(table_required(table, b"stsz")?)?;
        let fixed = sizes.uint(4)?;
        let count = sizes.uint(4)?;
        if count > MAX_SAMPLES || count > end {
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
            end,
            unordered: false,
            sync,
            next_sync: 0,
            times: entries(table_required(table, b"stts")?, 8)?,
            in_run: 0,
            delta: 0,
            untimed: false,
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
        let dts = self.dts;
        let (range, is_sync) = self.next_extent(media)?;
        Ok(SequenceSample {
            bytes: self.file.get(range).ok_or(Error::Truncated)?,
            dts,
            decode_duration: self.delta,
            pts: dts,
            duration: self.delta,
            is_sync,
            description_index: self.description,
        })
    }

    // The callback reader can validate the whole table without copying an
    // mdat, or creating a sparse in-memory buffer as large as a file offset.
    fn next_extent(&mut self, media: Option<&[Range<usize>]>) -> Result<(Range<usize>, bool)> {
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
            if self.in_run == 0 || (self.delta == 0) != self.untimed || self.in_run > self.remaining
            {
                return Err(Error::Invalid("time to sample"));
            }
        }
        let is_sync = self.sync.is_none() || self.next_sync == self.count - self.remaining + 1;
        if is_sync {
            self.advance_sync()?;
        }
        let range = self.pos..self.pos + len;
        self.pos += len;
        self.dts += u64::from(self.delta);
        self.remaining -= 1;
        self.in_chunk -= 1;
        self.in_run -= 1;
        Ok((range, is_sync))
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

impl super::SequenceTrack<'_> {
    /// Validate the local packet extents of one linear uncompressed track
    /// against ordered callback-reader media ranges. Each extent comes with
    /// its media duration. No part of the sample payload is read here.
    #[doc(hidden)]
    pub fn uncompressed_packet_ranges(
        &self,
        media: &[Range<usize>],
    ) -> Result<Vec<(Range<usize>, u32)>> {
        self.local()?;
        if media.is_empty()
            || media.iter().any(Range::is_empty)
            || media.windows(2).any(|p| p[0].end > p[1].start)
            || !self.primary()
            || self.descriptions().len() != 1
            || &self.descriptions()[0].kind != b"uncv"
            || !self.references().is_empty()
            || !self.auxiliary_types()?.is_empty()
            || table_optional(self.table, b"ctts")?.is_some()
            || table_optional(self.table, b"cslg")?.is_some()
        {
            return Err(Error::Unsupported("callback sequence layout"));
        }
        let mut cursor = Flat::with_extent(&[], media[media.len() - 1].end, self.table, 1)?;
        let mut result = Vec::new();
        result
            .try_reserve_exact(cursor.count)
            .map_err(|_| Error::Limit)?;
        while cursor.remaining != 0 {
            let (range, _) = cursor.next_extent(Some(media))?;
            if cursor.unordered {
                return Err(Error::Unsupported("non-monotone callback sequence"));
            }
            result.push((range, cursor.delta));
        }
        cursor.finish()?;
        if cursor.dts != self.duration {
            return Err(Error::Invalid("media duration or sample count"));
        }
        Ok(result)
    }
}

// Some old metadata writers restart each chunk at the same payload
// address. The fixed packet size guarantees that aliases are exact. Bound
// all logical packet bytes, including repeated extents, by actual media.
// A shifted or partially overlapping range must use the normal validator.
pub(super) fn legacy_metadata_timing(
    file: &[u8],
    media: &[Range<usize>],
    table: &[u8],
) -> Result<Option<(usize, u64)>> {
    let mut flat = Flat::new(file, table, 1)?;
    if flat.fixed == 0
        || flat.fixed.checked_mul(flat.count).ok_or(Error::Limit)?
            > media.iter().map(Range::len).sum()
        || table_optional(table, b"ctts")?.is_some()
        || table_optional(table, b"cslg")?.is_some()
    {
        return Ok(None);
    }
    let mut offsets = flat.offsets.0.chunks_exact(flat.offset_size);
    let first = offsets.next().ok_or(Error::Invalid("first chunk"))?;
    if !offsets.all(|o| o == first) {
        return Ok(None);
    }
    while flat.remaining != 0 {
        flat.step(Some(media))?;
    }
    flat.finish()?;
    Ok(Some((flat.count, flat.dts)))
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

/// Compressed bytes and decode duration only, suitable for raw C clients.
/// Presentation timestamps are intentionally unavailable through this view.
pub struct DecodePackets<'a>(SequenceSamples<'a>);

impl<'a> Iterator for DecodePackets<'a> {
    type Item = (&'a [u8], u32);
    fn next(&mut self) -> Option<Self::Item> {
        self.0.next().map(|s| (s.bytes, s.decode_duration))
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}
impl ExactSizeIterator for DecodePackets<'_> {}
impl std::iter::FusedIterator for DecodePackets<'_> {}

impl<'a> SequenceMovie<'a> {
    /// Validate all composition times before returning a raw packet, but
    /// retain only the table cursor for linear flat tracks. Complex layouts
    /// fall back to the same full validation as [Self::sample_iter].
    pub fn decode_packets(&self, id: u32) -> Result<DecodePackets<'a>> {
        let track = self.track(id).ok_or(Error::Missing("track ID"))?;
        track.local()?;
        if !self.is_fragmented()
            && track.descriptions().iter().all(|e| {
                matches!(
                    &e.kind,
                    b"hvc1"
                        | b"hev1"
                        | b"av01"
                        | b"avc1"
                        | b"avc3"
                        | b"vvc1"
                        | b"mjpg"
                        | b"j2ki"
                        | b"uncv"
                )
            })
            && table_optional(track.table, b"cslg")?.is_none()
        {
            if let Some(ctts) = table_optional(track.table, b"ctts")? {
                let open = || Flat::new(self.file, track.table, track.descriptions().len());
                if open()?.check_composition(&self.media, ctts, track.duration)? {
                    return Ok(DecodePackets(SequenceSamples {
                        source: Source::Table(open()?),
                    }));
                }
            }
        }
        // fdsc contains untimed frame descriptors. Restrict the exception
        // to flat, all-zero metadata with no composition or edit timeline.
        if !self.is_fragmented()
            && &track.handler == b"meta"
            && track.descriptions().len() == 1
            && &track.descriptions()[0].kind == b"fdsc"
            && entries(table_required(track.table, b"stts")?, 8)?
                .0
                .get(4..8)
                == Some(&[0; 4])
        {
            return self.untimed_metadata(id);
        }
        self.sample_iter(id).map(DecodePackets)
    }
}

impl Flat<'_, '_> {
    // Validate the same positive display deltas as composition::resolve.
    // Use a single bit per packet on a regular clock. For variable-rate
    // input, keep only a temporary signed timestamp per packet. Hidden
    // pictures and out-of-order chunk offsets require the general path.
    fn check_composition(
        mut self,
        media: &[Range<usize>],
        ctts: &[u8],
        duration: u64,
    ) -> Result<bool> {
        let mut r = Reader(ctts);
        let (version, _) = r.full(1, 0)?;
        let runs = r.uint(4)?;
        if runs > self.count || r.0.len() != runs * 8 {
            return Err(Error::Invalid("composition table size"));
        }
        let offset = |raw: u32| {
            if version == 0 {
                i64::from(raw)
            } else {
                i64::from(raw as i32)
            }
        };
        // If stts has one run and all offsets agree modulo its delta,
        // the display period is regular iff every rank occurs once.
        // Validate run lengths before multiplication, then walk the packet
        // extents as usual, even when no sorting is needed.
        let mut regular = None;
        if self.times.0.len() == 8 {
            let mut time = Reader(self.times.0);
            let count = time.uint(4)?;
            let delta = time.uint(4)? as i64;
            if count == self.count && delta != 0 && count as u64 * delta as u64 == duration {
                let mut times = Reader(r.0);
                let mut start = 0;
                let mut origin = i64::MAX;
                let mut aligned = true;
                for _ in 0..runs {
                    let n = times.uint(4)?;
                    let value = offset(times.uint(4)? as u32);
                    if n == 0 || n > count - start {
                        return Err(Error::Invalid("composition run"));
                    }
                    if value == i64::from(i32::MIN) {
                        return Ok(false);
                    }
                    if start != 0 && (value - origin) % delta != 0 {
                        aligned = false;
                        break;
                    }
                    origin = origin.min(start as i64 * delta + value);
                    start += n;
                }
                if aligned && start == count {
                    regular = Some((origin, delta));
                }
            }
        }
        let mut pts = Vec::new();
        let mut seen = Vec::new();
        if regular.is_some() {
            let words = self.count.div_ceil(64);
            seen.try_reserve_exact(words).map_err(|_| Error::Limit)?;
            seen.resize(words, 0u64);
        } else {
            pts.try_reserve_exact(self.count)
                .map_err(|_| Error::Limit)?;
        }
        for _ in 0..runs {
            let n = r.uint(4)?;
            let value = offset(r.uint(4)? as u32);
            if n == 0 || n > self.remaining {
                return Err(Error::Invalid("composition run"));
            }
            if value == i64::from(i32::MIN) {
                return Ok(false);
            }
            for _ in 0..n {
                let stamp = self.dts as i64 + value;
                self.next_extent(Some(media))?;
                if self.unordered {
                    return Ok(false);
                }
                if let Some((origin, delta)) = regular {
                    let rank = ((stamp - origin) / delta) as usize;
                    let mask = 1u64 << (rank % 64);
                    if rank >= self.count || seen[rank / 64] & mask != 0 {
                        return Err(Error::Invalid("duplicate or out-of-range composition time"));
                    }
                    seen[rank / 64] |= mask;
                } else {
                    pts.push(stamp);
                }
            }
        }
        self.finish()?;
        if self.remaining != 0 || self.dts != duration {
            return Err(Error::Invalid("composition count or duration"));
        }
        if regular.is_some() {
            return Ok(true);
        }
        pts.sort_unstable();
        let end = pts[0] + duration as i64;
        let mut next = end;
        for stamp in pts.into_iter().rev() {
            if !(1..=i64::from(u32::MAX)).contains(&(next - stamp)) {
                return Err(Error::Invalid("duplicate or out-of-range composition time"));
            }
            next = stamp;
        }
        Ok(true)
    }
}
