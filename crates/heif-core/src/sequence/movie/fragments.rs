// SPDX-License-Identifier: LGPL-3.0-or-later
//! Self-contained fragmented tracks. Retain trun slices rather than expanding
//! every track into a second set of per-sample records during enumeration.
use super::super::{
    Boxes, Error, MAX_PACKET, MAX_SAMPLES, Reader, Result, SequenceLimits, SequenceSample,
    SequenceTrack, composition, entries, full, optional, required, table_optional, table_required,
    ticks,
};
use std::{ops::Range, sync::Arc};

pub(super) const MAX_FRAGMENTS: usize = 65536;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Defaults {
    description: u32,
    duration: u32,
    size: u32,
    flags: u32,
}

#[derive(Clone, Debug)]
pub(super) struct Run<'a> {
    records: &'a [u8],
    defaults: Defaults,
    start: usize,
    pub(super) count: usize,
    fields: usize,
    signed: bool,
    first: Option<u32>,
}

fn field(r: &mut Reader<'_>, present: bool, default: u32) -> Result<u32> {
    if present {
        Ok(r.uint(4)? as u32)
    } else {
        Ok(default)
    }
}

struct Record {
    duration: u32,
    size: usize,
    sync: bool,
    flags: u32,
    offset: i64,
}

impl Run<'_> {
    // tfhd overrides trex, then per-sample fields override tfhd. The
    // first-sample flag, when present, is local to one trun.
    fn records(&self) -> impl Iterator<Item = Result<Record>> + '_ {
        (0..self.count).map(|i| self.record(i))
    }

    fn record(&self, i: usize) -> Result<Record> {
        let stride = (self.fields >> 8).count_ones() as usize * 4;
        let mut r = Reader(&self.records[i * stride..]);
        let d = self.defaults;
        let duration = field(&mut r, self.fields & 0x100 != 0, d.duration)?;
        let size = field(&mut r, self.fields & 0x200 != 0, d.size)? as usize;
        let flags = field(&mut r, self.fields & 0x400 != 0, d.flags)?;
        let flags = if i == 0 {
            self.first.unwrap_or(flags)
        } else {
            flags
        };
        let raw = field(&mut r, self.fields & 0x800 != 0, 0)?;
        let offset = if self.signed {
            i64::from(raw as i32)
        } else {
            i64::from(raw)
        };
        Ok(Record {
            duration,
            size,
            sync: flags & 0x10000 == 0,
            flags,
            offset,
        })
    }
}

impl<'a> SequenceTrack<'a> {
    // Preserve resolved tfhd/trex/first_sample_flags and the original
    // composition bits. Normalized PTS cannot recover a nonzero origin.
    pub(in crate::sequence) fn fragment_headers(
        &self,
    ) -> impl Iterator<Item = (u32, Option<(u8, u32)>)> + 'a {
        let runs = Arc::clone(&self.runs);
        let (mut run, mut index) = (0, 0);
        std::iter::from_fn(move || {
            let r = runs.get(run)?;
            let record = r.record(index).expect("validated track run");
            let timing =
                (r.fields & 0x800 != 0).then_some((u8::from(r.signed), record.offset as u32));
            index += 1;
            if index == r.count {
                run += 1;
                index = 0;
            }
            Some((record.flags, timing))
        })
    }
}

impl Record {
    fn sample<'a>(
        &self,
        file: &'a [u8],
        pos: usize,
        dts: u64,
        description_index: u32,
    ) -> SequenceSample<'a> {
        SequenceSample {
            bytes: &file[pos..pos + self.size],
            dts,
            decode_duration: self.duration,
            duration: self.duration,
            pts: dts,
            is_sync: self.sync,
            description_index,
        }
    }
}

/// Forward-only physical samples. All ranges and fields were checked in
/// read(). Retain one shared descriptor per trun, even when replayed.
#[derive(Clone)]
pub(in crate::sequence) struct FragmentSamples<'a> {
    file: &'a [u8],
    runs: Arc<Vec<Run<'a>>>,
    run: usize,
    index: usize,
    remaining: usize,
    pos: usize,
    dts: u64,
}

impl<'a> FragmentSamples<'a> {
    pub(super) fn new(track: &SequenceTrack<'a>, file: &'a [u8]) -> Option<Self> {
        if track.runs.is_empty() || track.prefix_media.is_some() || track.offsets {
            return None;
        }
        Some(Self {
            file,
            runs: Arc::clone(&track.runs),
            run: 0,
            index: 0,
            remaining: track.runs.iter().map(|r| r.count).sum(),
            pos: 0,
            dts: 0,
        })
    }
}
impl<'a> Iterator for FragmentSamples<'a> {
    type Item = SequenceSample<'a>;
    fn next(&mut self) -> Option<Self::Item> {
        let run = self.runs.get(self.run)?;
        if self.index == 0 {
            self.pos = run.start;
        }
        let rec = run.record(self.index).expect("validated track run");
        let sample = rec.sample(self.file, self.pos, self.dts, run.defaults.description);
        self.dts += u64::from(rec.duration);
        self.pos += rec.size;
        self.index += 1;
        self.remaining -= 1;
        if self.index == run.count {
            self.run += 1;
            self.index = 0;
        }
        Some(sample)
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.remaining, Some(self.remaining))
    }
}
impl ExactSizeIterator for FragmentSamples<'_> {}
impl std::iter::FusedIterator for FragmentSamples<'_> {}

#[derive(Clone, Default)]
struct State {
    id: u32,
    handler: [u8; 4],
    timescale: u32,
    duration: u64,
    kinds: Vec<[u8; 4]>,
    defaults: Option<Defaults>,
    initial_count: usize,
    count: usize,
    // The decode clock includes HEVC non-output samples. The media clock
    // used for edits and presentation excludes them, as with stbl/ctts.
    decode: u64,
    visible: u64,
    origin: Option<i64>,
    prefix_duration: bool,
    // Only the bounded window drops live hev1 parameters at a cut. Keep
    // enough information to refuse a late start with stale initialization.
    changed_hev1: Option<u32>,
}

// Separate borrowed run tables from owned clocks and descriptions. A reader
// can discard a fragment's tables without parsing moov again on every moof.
#[derive(Default)]
struct Tables<'a> {
    runs: Vec<Run<'a>>,
    side: Vec<super::super::annotations::Section<'a>>,
    offsets: bool,
}

struct Budget<'a> {
    limits: SequenceLimits,
    bytes: u64,
    media: &'a [Range<usize>],
    extents: Vec<Range<usize>>,
}

impl Budget<'_> {
    fn charge(&mut self, count: usize, total: usize) -> Result<()> {
        let limits = self.limits;
        if total > MAX_SAMPLES
            || self.extents.len() >= MAX_SAMPLES
            || (limits.max_sequence_frames != 0 && total > limits.max_sequence_frames as usize)
        {
            return Err(Error::Limit);
        }
        self.reserve(
            count * size_of::<SequenceSample>() + size_of::<Run>() + size_of::<Range<usize>>(),
        )
    }

    fn reserve(&mut self, size: usize) -> Result<()> {
        let limits = self.limits;
        self.bytes = self.bytes.checked_add(size as u64).ok_or(Error::Limit)?;
        if limits.max_index_bytes != 0 && self.bytes > limits.max_index_bytes {
            return Err(Error::Limit);
        }
        Ok(())
    }
}

// With empty_moov only stsd is populated. A regular initial movie
// can also precede the first fragment. Accumulate its decode clock from
// stts without allocating one record per sample during enumeration.
fn init(t: &SequenceTrack<'_>) -> Result<State> {
    t.local()?;
    for kind in [b"cslg", b"senc"] {
        if table_optional(t.table, kind)?.is_some() {
            return Err(Error::Unsupported("fragment sample side data"));
        }
    }
    let mut sizes = full(table_required(t.table, b"stsz")?)?;
    sizes.take(4)?;
    let count = sizes.uint(4)?;
    if count != 0 {
        let mut times = entries(table_required(t.table, b"stts")?, 8)?;
        let mut remaining = count;
        let mut decode = 0;
        // FFmpeg can set mdhd to the end of the last composition
        // interval, including a positive initial offset for B pictures.
        let mut end = i64::MIN;
        let mut origin = i64::MAX;
        let mut composition = table_optional(t.table, b"ctts")?.map(Reader);
        let mut signed = false;
        if let Some(c) = &mut composition {
            signed = c.full(1, 0)?.0 == 1;
            let runs = c.uint(4)?;
            if runs > count || c.0.len() != 8 * runs {
                return Err(Error::Invalid("composition table size"));
            }
        }
        let (mut left, mut offset) = (0, 0);
        while !times.0.is_empty() {
            let mut n = times.uint(4)?;
            let duration = times.uint(4)?;
            if n == 0 || n > remaining || duration == 0 {
                return Err(Error::Invalid("time to sample"));
            }
            remaining -= n;
            while n > 0 {
                if left == 0 {
                    if let Some(c) = &mut composition {
                        left = c.uint(4)?;
                        let raw = c.uint(4)? as u32;
                        if left == 0 || left > count {
                            return Err(Error::Invalid("composition run"));
                        }
                        offset = if signed {
                            i64::from(raw as i32)
                        } else {
                            i64::from(raw)
                        };
                        if offset == i64::from(i32::MIN) {
                            return Err(Error::Unsupported("non-output initial fragment table"));
                        }
                    } else {
                        left = n;
                    }
                }
                let consume = n.min(left);
                origin = origin.min(decode as i64 + offset);
                decode += consume as u64 * duration as u64;
                end = end.max(decode as i64 + offset);
                n -= consume;
                left -= consume;
            }
        }
        if remaining != 0 || left != 0 || composition.is_some_and(|c| !c.0.is_empty()) {
            return Err(Error::Invalid("media duration or sample count"));
        }
        return Ok(State {
            changed_hev1: None,
            initial_count: count,
            count,
            decode,
            visible: decode,
            origin: Some(origin),
            prefix_duration: t.duration == decode || u64::try_from(end) == Ok(t.duration),
            ..Default::default()
        });
    }
    sizes.end()?;
    let times = entries(table_required(t.table, b"stts")?, 8)?;
    // FFmpeg can leave a single zero-count unit-delta run in the
    // empty initialization table for constant-rate PCM. It contributes
    // no decode time and is never used as a fragment default.
    if &t.handler != b"soun" || times.0 != [0, 0, 0, 0, 0, 0, 0, 1] {
        times.end()?;
    }
    entries(table_required(t.table, b"stsc")?, 12)?.end()?;
    match (
        table_optional(t.table, b"stco")?,
        table_optional(t.table, b"co64")?,
    ) {
        (Some(d), None) => entries(d, 4)?.end()?,
        (None, Some(d)) => entries(d, 8)?.end()?,
        _ => return Err(Error::Invalid("chunk offset table")),
    }
    if let Some(sync) = table_optional(t.table, b"stss")? {
        entries(sync, 4)?.end()?;
    }
    if let Some(times) = table_optional(t.table, b"ctts")? {
        let mut r = Reader(times);
        r.full(1, 0)?;
        if r.uint(4)? != 0 {
            return Err(Error::Invalid("fragment composition table"));
        }
        r.end()?;
    }
    Ok(State::default())
}

mod stream;
pub use stream::{
    FragmentCheckpoint, FragmentPacket, FragmentPacketCheckpoint, FragmentReader, FragmentStatus,
    FragmentWindow,
};

fn initialize(
    tracks: &[SequenceTrack<'_>],
    mvex: &[u8],
    limits: SequenceLimits,
) -> Result<(Vec<State>, u64, Option<u64>)> {
    let mut states = Vec::with_capacity(tracks.len());
    let mut bytes = 0;
    for track in tracks.iter() {
        limits.check(track.table, &mut bytes)?;
        let mut state = init(track)?;
        state.id = track.id;
        state.handler = track.handler;
        state.duration = track.duration;
        state.timescale = track.timescale;
        state.kinds = track.descriptions().iter().map(|e| e.kind).collect();
        states.push(state);
    }
    let mut declared = None;
    for b in Boxes::new(mvex) {
        let b = b?;
        match &b.kind {
            b"trex" => {
                let mut r = full(b.payload)?;
                let i = track_index(&states, r.uint(4)? as u32)?;
                let d = Defaults {
                    description: r.uint(4)? as u32,
                    duration: r.uint(4)? as u32,
                    size: r.uint(4)? as u32,
                    flags: r.uint(4)? as u32,
                };
                r.end()?;
                if tracks[i].entry(d.description).is_none()
                    || states[i].defaults.replace(d).is_some()
                {
                    return Err(Error::Invalid("fragment track defaults"));
                }
            }
            b"mehd" => {
                let mut r = Reader(b.payload);
                let (version, _) = r.full(1, 0)?;
                if declared.replace(ticks(&mut r, version)?).is_some() {
                    return Err(Error::Invalid("duplicate fragment duration"));
                }
                r.end()?;
            }
            _ => {}
        }
    }
    Ok((states, bytes, declared))
}

fn read_moof<'a>(
    payload: &'a [u8],
    start: usize,
    previous: &mut Option<usize>,
    tracks: &mut [Tables<'a>],
    states: &mut [State],
    budget: &mut Budget<'_>,
) -> Result<()> {
    let mut header = full(required(payload, b"mfhd")?)?;
    let number = header.uint(4)?;
    header.end()?;
    if previous.replace(number).is_some_and(|n| number <= n) {
        return Err(Error::Invalid("fragment sequence number"));
    }
    let mut implicit = start;
    let before = budget.extents.len();
    for entry in Boxes::new(payload) {
        let traf = entry?;
        if &traf.kind == b"traf" {
            implicit = track_fragment(traf.payload, start, implicit, tracks, states, budget)?;
        }
    }
    if budget.extents.len() == before {
        return Err(Error::Invalid("empty movie fragment"));
    }
    Ok(())
}

fn disjoint(extents: &mut [Range<usize>]) -> Result<()> {
    extents.sort_unstable_by_key(|r| r.start);
    if extents.windows(2).any(|w| w[0].end > w[1].start) {
        return Err(Error::Invalid("overlapping fragment runs"));
    }
    Ok(())
}

fn validate_initial_auxiliary(
    file: &[u8],
    media: &[Range<usize>],
    t: &SequenceTrack<'_>,
) -> Result<()> {
    if let Some(initial) = super::super::annotations::Section::initial(file, t)? {
        initial.validate(media, |_| Ok(()))?;
    }
    Ok(())
}

pub(super) fn read<'a>(
    file: &'a [u8],
    media: &[Range<usize>],
    mvex: &[u8],
    tracks: &mut [SequenceTrack<'a>],
    scale: u32,
    movie_duration: u64,
    limits: SequenceLimits,
) -> Result<u64> {
    let (mut states, bytes, declared) = initialize(tracks, mvex, limits)?;
    let mut tables: Vec<_> = tracks.iter().map(|_| Tables::default()).collect();
    let hybrid = states.iter().any(|s| s.count != 0);
    let prefix_length = tracks.iter().map(|t| t.track_duration).max();
    let mut budget = Budget {
        limits,
        bytes,
        media,
        extents: Vec::new(),
    };
    let (mut previous, mut fragments, mut offset) = (None, 0, 0);
    for b in Boxes::new(file) {
        let b = b?;
        let start = offset;
        offset = b.payload_offset + b.payload.len();
        if &b.kind != b"moof" {
            continue;
        }
        if hybrid && fragments == 0 {
            // A hybrid's initial sample table can point only into leading
            // mdat boxes. Runs use disjoint subsequent mdat boxes.
            let n = media.partition_point(|m| m.end <= start);
            if n == 0 {
                return Err(Error::Invalid("missing initial media"));
            }
            for (t, state) in tracks.iter_mut().zip(&states) {
                t.prefix_media = (state.count != 0).then_some(n);
                if state.count != 0 {
                    validate_initial_auxiliary(file, &media[..n], t)?;
                }
            }
            budget.media = &media[n..];
        }
        fragments += 1;
        if fragments > MAX_FRAGMENTS {
            return Err(Error::Limit);
        }
        read_moof(
            b.payload,
            start,
            &mut previous,
            &mut tables,
            &mut states,
            &mut budget,
        )?;
    }
    disjoint(&mut budget.extents)?;
    let mut longest = 0;
    for ((t, state), table) in tracks.iter_mut().zip(states).zip(tables) {
        if fragments == 0 {
            // mvex is also valid for a complete initial movie. Require
            // defaults and a self-contained, non-empty sample table.
            if state.defaults.is_none() || state.count == 0 || media.is_empty() {
                return Err(Error::Invalid("incomplete initial movie"));
            }
            validate_initial_auxiliary(file, media, t)?;
        }
        t.runs = Arc::new(table.runs);
        t.side = table.side;
        t.offsets = table.offsets;
        finish_track(t, &state, scale)?;
        longest = longest.max(t.track_duration);
    }
    if declared.is_some_and(|n| n != 0 && n != longest)
        || (movie_duration != 0
            && movie_duration != longest
            && !(hybrid && Some(movie_duration) == prefix_length))
    {
        return Err(Error::Invalid("fragment movie duration"));
    }
    Ok(longest)
}

fn finish_track(t: &mut SequenceTrack<'_>, state: &State, scale: u32) -> Result<()> {
    let extended = t.prefix_media.is_some() && !t.runs.is_empty();
    if state.visible == 0
        || (t.duration != 0 && t.duration != state.visible && !(extended && state.prefix_duration))
    {
        return Err(Error::Invalid("fragment media duration"));
    }
    let prefix_duration = t.duration;
    t.duration = state.visible;
    if !extended && t.track_duration != 0 {
        return Ok(());
    }
    let Some(edts) = optional(t.trak, b"edts")? else {
        // Round once on the complete track, never once per fragment.
        t.track_duration = t.movie_ticks(t.duration, scale)?;
        return Ok(());
    };
    let (list, total, repeat, open) =
        super::super::edits::read_list(edts, state.origin.unwrap_or(0), t, Some(scale))?;
    if repeat != 0 {
        if t.track_duration == 0 {
            return Err(Error::Unsupported("unspecified fragment repeat duration"));
        }
        return Ok(());
    }

    // Only an open final media edit grows with later runs. A bounded cut
    // stays bounded, even at the end of the initial table. FFmpeg's hybrid
    // tkhd describes that table, including delays and excluding priming.
    if t.track_duration != 0 && t.track_duration != total {
        if !open || !state.prefix_duration {
            return Err(Error::Invalid("fragment edit duration"));
        }
        let last = list.last().ok_or(Error::Invalid("edit count"))?;
        let prefix = prefix_duration.saturating_sub(last.media_time.unwrap_or(0));
        let gap = total - last.duration;
        let expected = t.movie_ticks(prefix, scale)?;
        let actual = t.track_duration.checked_sub(gap);
        // FFmpeg rounds a positive start delay down for elst but rounds
        // the combined end up for tkhd. The lost fraction of a movie tick
        // can put tkhd one tick beyond gap + ceil(initial media span).
        let delayed = list.len() == 2
            && last.media_time == Some(0)
            && t.timescale > scale
            && actual.and_then(|n| n.checked_sub(1)) == Some(expected);
        if actual != Some(expected) && !delayed {
            return Err(Error::Invalid("fragment edit duration"));
        }
    }
    t.open_edit = open;
    t.track_duration = total;
    Ok(())
}

fn track_index(tracks: &[State], id: u32) -> Result<usize> {
    tracks
        .iter()
        .position(|t| t.id == id)
        .ok_or(Error::Invalid("fragment track ID"))
}

fn track_fragment<'a>(
    traf: &'a [u8],
    moof: usize,
    implicit: usize,
    tracks: &mut [Tables<'a>],
    states: &mut [State],
    budget: &mut Budget<'_>,
) -> Result<usize> {
    let mut tfhd = Reader(required(traf, b"tfhd")?);
    // Duration-is-empty would require a gap in the media timeline.
    let (_, flags) = tfhd.full(0, 0x02003b)?;
    let i = track_index(states, tfhd.uint(4)? as u32)?;
    let (t, state) = (&mut tracks[i], &mut states[i]);
    let base = if flags & 1 != 0 {
        tfhd.uint(8)?
    } else if flags & 0x020000 != 0 {
        moof
    } else {
        implicit
    };
    let d = state.defaults.ok_or(Error::Missing("trex"))?;
    let defaults = Defaults {
        description: field(&mut tfhd, flags & 2 != 0, d.description)?,
        duration: field(&mut tfhd, flags & 8 != 0, d.duration)?,
        size: field(&mut tfhd, flags & 16 != 0, d.size)?,
        flags: field(&mut tfhd, flags & 32 != 0, d.flags)?,
    };
    tfhd.end()?;
    let &kind = state
        .kinds
        .get(defaults.description.wrapping_sub(1) as usize)
        .ok_or(Error::Invalid("fragment description index"))?;
    let entry = super::SequenceEntry { kind, uri: None };
    if matches!(&state.handler, b"pict" | b"vide" | b"auxv") && !super::visual(&entry) {
        return Err(Error::Unsupported("nonvisual sample description"));
    }
    if matches!(&entry.kind, b"encv" | b"enca") {
        return Err(Error::Unsupported("encrypted sequence"));
    }
    if let Some(data) = optional(traf, b"tfdt")? {
        let mut r = Reader(data);
        let (version, _) = r.full(1, 0)?;
        if ticks(&mut r, version)? != state.decode {
            return Err(Error::Unsupported("discontinuous fragment decode time"));
        }
        r.end()?;
    }
    let mut next = base;
    let before = state.count;
    let run_start = t.runs.len();
    let mut auxiliary = false;
    let mut groups = false;
    for b in Boxes::new(traf) {
        let b = b?;
        match &b.kind {
            b"trun" => {}
            b"saiz" | b"saio" => {
                auxiliary = true;
                continue;
            }
            b"sgpd" | b"sbgp" => {
                groups = true;
                continue;
            }
            b"senc" => {
                return Err(Error::Unsupported("fragment sample side data"));
            }
            _ => continue,
        }
        let mut r = Reader(b.payload);
        let (version, fields) = r.full(1, 0xf05)?;
        let count = r.uint(4)?;
        if count == 0 || fields & 0x404 == 0x404 {
            return Err(Error::Invalid("track run fields"));
        }
        if count > MAX_SAMPLES {
            return Err(Error::Limit);
        }
        budget.charge(count, state.count + count)?;
        let start = if fields & 1 != 0 {
            base.checked_add_signed(r.uint(4)? as i32 as isize)
                .ok_or(Error::Invalid("fragment data offset"))?
        } else {
            next
        };
        let first = if fields & 4 != 0 {
            Some(r.uint(4)? as u32)
        } else {
            None
        };
        if r.0.len() != count * (fields >> 8).count_ones() as usize * 4 {
            return Err(Error::Invalid("track run size"));
        }
        let run = Run {
            records: r.0,
            defaults,
            start,
            count,
            fields,
            first,
            signed: version == 1,
        };
        let pos = budget.media.partition_point(|m| m.end <= start);
        let mdat = budget
            .media
            .get(pos)
            .filter(|m| m.contains(&start))
            .ok_or(Error::Invalid("fragment outside mdat"))?;
        next = start;
        t.offsets |= fields & 0x800 != 0 && super::visual(&entry);
        for record in run.records() {
            let record = record?;
            if record.size > MAX_PACKET {
                return Err(Error::Limit);
            }
            if record.size == 0 || record.size > mdat.end - next || record.duration == 0 {
                return Err(Error::Invalid("fragment sample extent or duration"));
            }
            if state.count == 0 && !record.sync {
                return Err(Error::Unsupported("non-sync start"));
            }
            if record.offset != 0 && !super::visual(&entry) {
                return Err(Error::Unsupported("non-visual composition timing"));
            }
            if record.offset == i64::from(i32::MIN) {
                if !matches!(&entry.kind, b"hvc1" | b"hev1") {
                    return Err(Error::Unsupported("non-output marker requires HEVC"));
                }
            } else {
                let pts = state.decode as i64 + record.offset;
                state.origin = Some(state.origin.map_or(pts, |old| old.min(pts)));
                state.visible += u64::from(record.duration);
            }
            state.decode += u64::from(record.duration);
            state.count += 1;
            next += record.size;
        }
        budget.extents.try_reserve(1).map_err(|_| Error::Limit)?;
        budget.extents.push(start..next);
        let runs = &mut t.runs;
        runs.try_reserve(1).map_err(|_| Error::Limit)?;
        runs.push(run);
    }
    if state.count == before {
        return Err(Error::Invalid("empty track fragment"));
    }
    if auxiliary || groups {
        use super::super::annotations::Section;
        let runs = &t.runs[run_start..];
        let n = if auxiliary { runs.len() } else { 0 };
        budget.reserve(size_of::<Section>() + n * size_of::<usize>())?;
        let mut section = Section {
            table: traf,
            first: before,
            count: state.count - before,
            base,
            chunks: Vec::new(),
        };
        if auxiliary {
            section
                .chunks
                .try_reserve_exact(n)
                .map_err(|_| Error::Limit)?;
            let mut index = 0;
            for run in runs {
                section.chunks.push(index);
                index += run.count;
            }
            section.validate(budget.media, |span| {
                if budget.extents.len() >= MAX_SAMPLES {
                    return Err(Error::Limit);
                }
                budget.reserve(size_of::<Range<usize>>())?;
                budget.extents.try_reserve(1).map_err(|_| Error::Limit)?;
                budget.extents.push(span);
                Ok(())
            })?;
        }
        t.side.try_reserve(1).map_err(|_| Error::Limit)?;
        t.side.push(section);
    }
    Ok(next)
}

pub(super) fn index<'a>(
    file: &'a [u8],
    media: &[Range<usize>],
    t: &SequenceTrack<'a>,
    max_bytes: usize,
    keep: bool,
) -> Result<(Vec<SequenceSample<'a>>, composition::Composition)> {
    let count: usize = t.runs.iter().map(|r| r.count).sum();
    let mut samples = Vec::new();
    let mut reordered = t.offsets;
    let (mut dts, mut hidden) = (0, 0);
    if t.prefix_media.is_some() {
        samples = super::super::index(file, media, t.table, t.entries.len())?;
        if max_bytes != 0 && samples.iter().any(|s| s.bytes.len() > max_bytes) {
            return Err(Error::Limit);
        }
        let last = samples
            .last()
            .ok_or(Error::Invalid("empty initial samples"))?;
        dts = last.dts + u64::from(last.decode_duration);
        if let Some(ctts) = table_optional(t.table, b"ctts")? {
            if !t.entries.iter().all(super::visual) {
                return Err(Error::Unsupported("non-visual composition timing"));
            }
            hidden = composition::offsets(ctts, &t.entries, &mut samples, dts)?.hidden;
            reordered = true;
        }
    }
    samples.try_reserve_exact(count).map_err(|_| Error::Limit)?;
    for run in t.runs.iter() {
        let mut pos = run.start;
        for record in run.records() {
            let record = record?;
            if max_bytes != 0 && record.size > max_bytes {
                return Err(Error::Limit);
            }
            let end = pos + record.size;
            let mut sample = record.sample(file, pos, dts, run.defaults.description);
            if reordered {
                if record.offset == i64::from(i32::MIN) {
                    hidden += 1;
                    sample.pts = i64::MIN as u64;
                } else {
                    sample.pts = (dts as i64 + record.offset) as u64;
                }
            }
            samples.push(sample);
            pos = end;
            dts += u64::from(record.duration);
        }
    }
    let map = if !reordered {
        composition::Composition::default()
    } else {
        composition::resolve(&mut samples, t.duration, hidden, keep)?
    };
    Ok((samples, map))
}
