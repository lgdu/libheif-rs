// SPDX-License-Identifier: LGPL-3.0-or-later
//! Incremental input. Offsets survive Vec growth. A complete moof can be
//! validated before the media arrives, but its packets stay private until
//! all referenced bytes (including side data) are in closed mdat boxes.
use super::super::{
    Error, FileType, Range, Reader, Result, SequenceLimits, SequenceMovie, required,
};
use super::{Budget, MAX_FRAGMENTS, MAX_SAMPLES, State, disjoint, initialize, read_moof};
use crate::sequence::{SequenceTrack, edits, optional};
use std::collections::VecDeque;

mod window;
pub use window::{FragmentCheckpoint, FragmentPacketCheckpoint, FragmentWindow};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FragmentStatus {
    /// A header, payload, or the next fragment is still expected.
    NeedMore,
    /// At least one packet can be taken now.
    Ready,
    /// End of input was confirmed and all packets were taken.
    Finished,
}

/// A physical packet in track decode order. Clocks are in that track's
/// media ticks before applying edits. The first presentation time can
/// be negative or nonzero. For normalized presentation times and display
/// durations use the finalized movie's sample iterator.
#[derive(Debug, Clone, Copy)]
pub struct FragmentPacket<'a> {
    pub track_id: u32,
    pub timescale: u32,
    /// None for a sample in the initial, non-fragmented sample table.
    pub fragment: Option<u32>,
    /// Zero-based, counts decode-only samples too.
    pub sample_index: usize,
    pub description_index: u32,
    pub bytes: &'a [u8],
    pub dts: u64,
    /// None denotes a decode-only HEVC packet.
    pub pts: Option<i64>,
    pub decode_duration: u32,
    pub is_sync: bool,
}

// Store a cursor per trun rather than one entry per compressed packet.
// A prefix sample uses a one-record cursor with constant defaults.
#[derive(Clone)]
struct Cursor {
    id: u32,
    scale: u32,
    fragment: Option<u32>,
    sample: usize,
    dts: u64,
    offset: usize,
    index: usize,
    records: Range<usize>,
    run: super::Run<'static>,
    prefix_pts: i64,
}

impl Cursor {
    fn next<'a>(&mut self, file: &'a [u8]) -> FragmentPacket<'a> {
        let run = super::Run {
            records: &file[self.records.clone()],
            ..self.run
        };
        let r = run.record(self.index).expect("validated fragment record");
        let packet = FragmentPacket {
            track_id: self.id,
            timescale: self.scale,
            fragment: self.fragment,
            sample_index: self.sample + self.index,
            description_index: run.defaults.description,
            bytes: &file[self.offset..self.offset + r.size],
            dts: self.dts,
            pts: if self.fragment.is_none() {
                Some(self.prefix_pts)
            } else if r.offset == i64::from(i32::MIN) {
                None
            } else {
                Some(self.dts as i64 + r.offset)
            },
            decode_duration: r.duration,
            is_sync: r.sync,
        };
        self.offset += r.size;
        self.dts += u64::from(r.duration);
        self.index += 1;
        packet
    }
}

/// Incrementally demux an initialization movie and successive moof/mdat
/// segments. A fragment may reference multiple following media boxes, but
/// must finish before the next moof. No backward references between segments.
/// Input is retained up to the caller's byte limit so a finished movie can
/// be replayed or sought without copying the compressed payloads.
pub struct FragmentReader {
    file: Vec<u8>,
    cap: usize,
    // A separate opt-in cap for the live byte window and its delivery
    // queues. The parser's independent index limits remain in force.
    storage_cap: Option<usize>,
    limits: SequenceLimits,
    // Logical file position = discarded + local offset for the live
    // segment. The immutable initialization prefix stays at file[0..].
    discarded: usize,
    pos: usize,
    moov: Option<Range<usize>>,
    declared: Option<u64>,
    final_box: bool,
    prefix: Vec<Range<usize>>,
    states: Vec<State>,
    previous: Option<usize>,
    fragments: usize,
    media: usize,
    extents: usize,
    index_bytes: u64,
    pending: VecDeque<Range<usize>>,
    queue: VecDeque<Cursor>,
    ready: usize,
    error: Option<Error>,
    sealed: bool,
}

impl FragmentReader {
    pub fn new(max_input_bytes: usize) -> Self {
        Self::with_limits(max_input_bytes, SequenceLimits::default())
    }

    pub fn with_limits(max_input_bytes: usize, limits: SequenceLimits) -> Self {
        Self {
            file: Vec::new(),
            cap: max_input_bytes,
            storage_cap: None,
            limits,
            discarded: 0,
            pos: 0,
            moov: None,
            declared: None,
            final_box: false,
            prefix: Vec::new(),
            states: Vec::new(),
            previous: None,
            fragments: 0,
            media: 0,
            extents: 0,
            index_bytes: 0,
            pending: VecDeque::new(),
            queue: VecDeque::new(),
            ready: 0,
            error: None,
            sealed: false,
        }
    }

    fn storage_bytes(&self) -> usize {
        self.file.capacity()
            + self.queue.capacity() * size_of::<Cursor>()
            + (self.pending.capacity() + self.prefix.capacity()) * size_of::<Range<usize>>()
    }

    fn trim_queues(&mut self) {
        if self.storage_cap.is_some() {
            self.file.shrink_to_fit();
            self.prefix = Vec::new();
            self.pending = VecDeque::new();
            self.queue = VecDeque::new();
        }
    }

    fn ensure_extra<T>(&self, additional: usize) -> Result<()> {
        if let Some(cap) = self.storage_cap {
            let remaining = cap.saturating_sub(self.storage_bytes());
            if additional > remaining / size_of::<T>() {
                return Err(Error::Limit);
            }
        }
        Ok(())
    }

    /// Bytes received so far. After successful finish these can be passed
    /// directly to a sequence decoder, including for random access.
    pub fn bytes(&self) -> &[u8] {
        &self.file
    }

    pub fn status(&self) -> Result<FragmentStatus> {
        if let Some(err) = self.error {
            return Err(err);
        }
        Ok(if self.ready != 0 {
            FragmentStatus::Ready
        } else if self.sealed {
            FragmentStatus::Finished
        } else {
            FragmentStatus::NeedMore
        })
    }

    /// Append exactly the next bytes, with no overlap. Malformed closed
    /// boxes and resource limit errors are terminal. A short read is not.
    pub fn push(&mut self, chunk: &[u8]) -> Result<FragmentStatus> {
        self.status()?;
        if self.sealed {
            return Err(Error::Invalid("closed fragment stream"));
        }
        if chunk.len() > self.cap - self.file.len() || self.file.try_reserve(chunk.len()).is_err() {
            self.error = Some(Error::Limit);
            return Err(Error::Limit);
        }
        self.file.extend_from_slice(chunk);
        self.scan(false, self.cap)?;
        self.status()
    }

    /// Returns None when more input is needed, after EOF or on error.
    /// Packet order across tracks is unspecified.
    pub fn next_packet(&mut self) -> Option<FragmentPacket<'_>> {
        if self.ready == 0 || self.error.is_some() {
            return None;
        }
        let cursor = self.queue.front_mut()?;
        let packet = cursor.next(&self.file);
        if cursor.index == cursor.run.count {
            self.ready -= 1;
            self.queue.pop_front();
        }
        Some(packet)
    }

    /// Mark end of input. Truncated means more bytes can be appended and
    /// finish retried. With unspecified durations, a whole-fragment boundary
    /// is also a valid EOF, so signal EOF only when the transport ends.
    pub fn finish(&mut self) -> Result<SequenceMovie<'_>> {
        self.check_end()?;
        let result = SequenceMovie::parse_with_limits(&self.file, self.limits)
            .and_then(|movie| {
                for track in movie.tracks() {
                    movie.sample_iter(track.id)?;
                }
                Ok(movie)
            })
            .map_err(closed_error);
        self.error = result.as_ref().err().copied();
        self.sealed = result.is_ok();
        result
    }

    fn check_end(&mut self) -> Result<()> {
        self.status()?;
        if !self.sealed {
            self.scan(true, self.cap)?;
            if self.pos != self.file.len()
                || !self.pending.is_empty()
                || (self.fragments == 0
                    && (self.prefix.is_empty() || !self.states.iter().any(|s| s.count > 0)))
            {
                return Err(Error::Truncated);
            }
            let timing = self.awaiting_media().map_err(closed_error);
            let err = match timing {
                Ok(true) if self.file.len() < self.cap && !self.final_box => {
                    return Err(Error::Truncated);
                }
                Ok(true) => Some(Error::Invalid("incomplete fragment timeline")),
                Err(err) => Some(err),
                // A short file may end after the initial mdat. Only publish
                // its packets at confirmed EOF or when the first moof arrives.
                Ok(false) if self.fragments == 0 => self.finish_prefix().err().map(closed_error),
                Ok(false) => None,
            };
            if let Some(err) = err {
                self.error = Some(err);
                return Err(err);
            }
        }
        Ok(())
    }

    // At a complete moof/mdat boundary mdhd may be zero. Check the other
    // clocks before sealing the stream, without reparsing the received runs.
    fn awaiting_media(&self) -> Result<bool> {
        let init = self.moov.clone().ok_or(Error::Missing("moov"))?;
        let mut movie = SequenceMovie::initial(&self.file, &self.file[init], true, self.limits)?;
        let prefix = self.states.iter().any(|s| s.initial_count != 0)
            && movie.tracks().iter().map(|t| t.track_duration).max() == Some(movie.duration);
        let mut target = if prefix { 0 } else { movie.duration };
        if let Some(n) = self.declared.filter(|&n| n != 0) {
            if target != 0 && target != n {
                return Err(Error::Invalid("fragment movie duration"));
            }
            target = n;
        }
        let mut waiting = false;
        let mut longest = 0;
        let mut variable = false;
        for (s, t) in self.states.iter().zip(&mut movie.tracks) {
            if s.visible == 0 || (!s.prefix_duration && s.visible < s.duration) {
                waiting = true;
                variable = true;
                continue;
            }
            let (length, grows, short) = track_progress(s, t, movie.timescale)?;
            longest = longest.max(length);
            variable |= grows;
            waiting |= short;
        }
        if target != 0 && longest != target {
            if longest > target || !variable {
                return Err(Error::Invalid("fragment movie duration"));
            }
            waiting = true;
        }
        Ok(waiting)
    }

    fn scan(&mut self, eof: bool, cap: usize) -> Result<()> {
        while self.pos < self.file.len() {
            let start = self.pos;
            let (kind, data) = match header(&self.file[start..], start, cap, eof) {
                Ok((_, ref data)) if data.end > self.file.len() => break,
                Ok(v) => v,
                Err(Error::Truncated) => break,
                Err(err) => {
                    self.error = Some(err);
                    return Err(err);
                }
            };
            // An open-ended mdat can still grow after a premature finish.
            if self.file[start..start + 4] == [0; 4]
                && &kind == b"mdat"
                && self
                    .pending
                    .back()
                    .is_some_and(|r| r.end > self.discarded + data.end)
            {
                break;
            }
            let end = data.end;
            if let Err(err) = self.consume(kind, data).map_err(closed_error) {
                self.error = Some(err);
                return Err(err);
            }
            self.final_box = self.file[start..start + 4] == [0; 4];
            self.pos = end;
        }
        Ok(())
    }

    fn consume(&mut self, kind: [u8; 4], data: Range<usize>) -> Result<()> {
        if (self.pos == 0) != (&kind == b"ftyp") {
            return Err(Error::Invalid("sequence ftyp"));
        }
        let absolute = self.discarded + data.start..self.discarded + data.end;
        if &kind != b"mdat" && self.pending.front().is_some_and(|r| r.start < absolute.end) {
            return Err(Error::Invalid("fragment outside mdat"));
        }
        match &kind {
            b"ftyp" => {
                FileType::parse(&self.file).map_err(|_| Error::Invalid("sequence ftyp"))?;
            }
            b"moov" => {
                if self.moov.is_some() {
                    return Err(Error::Invalid("duplicate moov"));
                }
                let moov = &self.file[data.clone()];
                let movie = SequenceMovie::initial(&self.file, moov, true, self.limits)?;
                movie.check_links()?;
                (self.states, self.index_bytes, self.declared) =
                    initialize(movie.tracks(), required(moov, b"mvex")?, self.limits)?;
                self.moov = Some(data);
            }
            b"moof" => self.fragment(data)?,
            b"mdat" => {
                self.media += 1;
                if self.media > MAX_FRAGMENTS {
                    return Err(Error::Limit);
                }
                if self.fragments == 0 {
                    if self.media > 1024 {
                        return Err(Error::Limit);
                    }
                    if self.storage_cap.is_some() && self.prefix.len() == self.prefix.capacity() {
                        self.ensure_extra::<Range<usize>>(1)?;
                        self.prefix.try_reserve_exact(1).map_err(|_| Error::Limit)?;
                    }
                    self.prefix.push(data);
                    return Ok(());
                }
                while let Some(span) = self.pending.front() {
                    if span.start >= absolute.end {
                        break;
                    }
                    if span.start < absolute.start || span.end > absolute.end {
                        return Err(Error::Invalid("fragment outside mdat"));
                    }
                    self.pending.pop_front();
                }
                if self.pending.is_empty() {
                    self.ready = self.queue.len();
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn finish_prefix(&mut self) -> Result<()> {
        SequenceMovie::parse_with_limits(&self.file, self.limits)?;
        let mut budget = Budget {
            limits: self.limits,
            bytes: self.index_bytes,
            media: &[],
            extents: Vec::new(),
        };
        self.queue_prefix(&mut budget)
    }

    fn queue_prefix(&mut self, budget: &mut Budget<'_>) -> Result<()> {
        let init = self.moov.clone().ok_or(Error::Missing("moov"))?;
        let movie = SequenceMovie::initial(&self.file, &self.file[init], true, self.limits)?;
        for (t, s) in movie.tracks().iter().zip(&self.states) {
            if s.count > 0 {
                let extra = size_of::<Cursor>() - size_of::<super::SequenceSample>();
                budget.reserve(s.count * extra)?;
                if self.storage_cap.is_some() {
                    let extra = (s.count + self.queue.len()).saturating_sub(self.queue.capacity());
                    self.ensure_extra::<Cursor>(extra)?;
                    self.queue
                        .try_reserve_exact(s.count)
                        .map_err(|_| Error::Limit)?;
                }
                append_prefix(&mut self.queue, &self.file, &self.prefix, t, s)?;
            }
        }
        self.ready = self.queue.len();
        Ok(())
    }

    fn fragment(&mut self, data: Range<usize>) -> Result<()> {
        if !self.pending.is_empty() {
            return Err(Error::Invalid("unfinished fragment media"));
        }
        self.fragments += 1;
        if self.fragments > MAX_FRAGMENTS {
            return Err(Error::Limit);
        }
        if self.moov.is_none() {
            return Err(Error::Missing("moov"));
        }
        let mut tables: Vec<_> = self
            .states
            .iter()
            .map(|_| super::Tables::default())
            .collect();
        let future = (self.discarded + data.end)..usize::MAX;
        let mut budget = Budget {
            limits: self.limits,
            bytes: self.index_bytes,
            // Validate the run layout now. Match against actual mdat
            // boundaries separately before making any packets available.
            media: std::slice::from_ref(&future),
            extents: Vec::new(),
        };
        if self.fragments == 1 && self.states.iter().any(|s| s.count != 0) {
            self.queue_prefix(&mut budget)?;
        }
        let before: Vec<_> = self.states.iter().map(|s| (s.count, s.decode)).collect();
        read_moof(
            &self.file[data],
            self.discarded + self.pos,
            &mut self.previous,
            &mut tables,
            &mut self.states,
            &mut budget,
        )?;
        disjoint(&mut budget.extents)?;
        self.extents += budget.extents.len();
        if self.extents > MAX_SAMPLES || budget.extents.last().is_some_and(|r| r.end > self.cap) {
            return Err(Error::Limit);
        }
        if self.storage_cap.is_some() {
            // One cursor per trun, not one allocation per sample. The
            // compressed bytes themselves remain borrowed from file.
            self.pending = VecDeque::new();
            let runs: usize = tables.iter().map(|t| t.runs.len()).sum();
            self.ensure_extra::<Cursor>(
                (runs + self.queue.len()).saturating_sub(self.queue.capacity()),
            )?;
            self.queue
                .try_reserve_exact(runs)
                .map_err(|_| Error::Limit)?;
            self.ensure_extra::<Range<usize>>(budget.extents.len())?;
            self.pending
                .try_reserve_exact(budget.extents.len())
                .map_err(|_| Error::Limit)?;
        }
        for ((t, (mut sample, mut dts)), state) in tables.iter().zip(before).zip(&self.states) {
            let duration = state.duration;
            if duration != 0 && !state.prefix_duration && state.visible > duration {
                return Err(Error::Invalid("fragment media duration"));
            }
            self.queue
                .try_reserve(t.runs.len())
                .map_err(|_| Error::Limit)?;
            for run in t.runs.iter() {
                let begin = run.records.as_ptr().addr() - self.file.as_ptr().addr();
                self.queue.push_back(Cursor {
                    id: state.id,
                    scale: state.timescale,
                    fragment: self.previous.map(|n| n as u32),
                    sample,
                    dts,
                    offset: run.start - self.discarded,
                    index: 0,
                    records: begin..begin + run.records.len(),
                    run: super::Run {
                        records: &[],
                        ..*run
                    },
                    prefix_pts: 0,
                });
                sample += run.count;
                if sample < state.count {
                    for r in run.records() {
                        dts += u64::from(r?.duration);
                    }
                }
            }
        }
        self.index_bytes = budget.bytes;
        if self.storage_cap.is_some() {
            self.pending.extend(budget.extents);
        } else {
            self.pending = budget.extents.into();
        }
        Ok(())
    }
}

// Current presentation length, whether it can grow, and whether this track
// still needs packets. Only a media clock without a fixed end can grow.
fn track_progress(s: &State, t: &mut SequenceTrack<'_>, scale: u32) -> Result<(u64, bool, bool)> {
    let flexible = s.duration == 0 || s.prefix_duration;
    let declared = t.track_duration != 0 && s.initial_count == 0;
    if declared && !flexible {
        return Ok((t.track_duration, false, false));
    }
    let Some(edts) = optional(t.trak, b"edts")? else {
        let observed = t.movie_ticks(s.visible, scale)?;
        return if declared {
            Ok((t.track_duration, false, observed < t.track_duration))
        } else {
            Ok((observed, flexible, false))
        };
    };

    let origin = s.origin.unwrap_or(0);
    let clock = (!declared).then_some(scale);
    t.duration = s.visible;
    let mut list = edits::read_list(edts, origin, t, clock);
    // A forward edit can start in a later fragment. Revalidate the entire
    // list against a possible future end so a malformed edit stays terminal.
    let max_end = s.visible + (MAX_SAMPLES - s.count) as u64 * u64::from(u32::MAX);
    let mut short = false;
    if flexible && list.is_err() {
        t.duration = max_end;
        if let Ok(future) = edits::read_list(edts, origin, t, clock) {
            list = Ok(future);
            short = true;
        }
    }
    let (entries, total, repeat, open) = list?;
    if repeat != 0 && t.track_duration == 0 {
        return Err(Error::Unsupported("unspecified fragment repeat duration"));
    }
    let mut length = if declared || repeat != 0 {
        t.track_duration
    } else {
        total
    };
    if !flexible {
        return Ok((length, false, false));
    }
    for e in &entries {
        let Some(start) = e.media_time else { continue };
        if open {
            // If priming is longer than the available media, only the
            // preceding gaps have known durations so far.
            if short {
                length = total - e.duration;
            }
            continue;
        }
        let ticks = u128::from(e.duration)
            * u128::from(s.timescale)
            * u128::from(e.signed_rate().unsigned_abs());
        let span = ticks.div_ceil(u128::from(scale) << 16);
        if e.signed_rate() < 0 {
            if span > u128::from(start) {
                return Err(Error::Invalid("reverse edit outside media"));
            }
            continue;
        }
        // A single full-media entry can round up by part of a movie tick.
        if entries.len() == 1
            && e.rate == 65536
            && (start == 0 || &s.handler == b"soun")
            && e.duration <= t.movie_ticks(s.visible.saturating_sub(start), scale)?
        {
            continue;
        }
        let end = u128::from(start) + span.max(1);
        if end > u128::from(max_end) {
            return Err(Error::Invalid("edit outside media"));
        }
        short |= end > u128::from(s.visible);
    }
    Ok((length, open, short))
}

fn append_prefix(
    queue: &mut VecDeque<Cursor>,
    file: &[u8],
    media: &[Range<usize>],
    t: &super::SequenceTrack<'_>,
    state: &State,
) -> Result<()> {
    super::validate_initial_auxiliary(file, media, t)?;
    let mut samples = super::super::super::index(file, media, t.table, t.entries.len())?;
    if let Some(ctts) = super::table_optional(t.table, b"ctts")? {
        super::composition::offsets(ctts, &t.entries, &mut samples, state.decode)?;
    }
    queue.try_reserve(samples.len()).map_err(|_| Error::Limit)?;
    for (i, s) in samples.iter().enumerate() {
        let offset = s.bytes.as_ptr().addr() - file.as_ptr().addr();
        queue.push_back(Cursor {
            id: t.id,
            scale: t.timescale,
            fragment: None,
            sample: i,
            dts: s.dts,
            offset,
            index: 0,
            records: 0..0,
            run: super::Run {
                records: &[],
                defaults: super::Defaults {
                    description: s.description_index,
                    duration: s.decode_duration,
                    size: s.bytes.len() as u32,
                    flags: if s.is_sync { 0 } else { 0x10000 },
                },
                start: offset,
                count: 1,
                fields: 0,
                signed: false,
                first: None,
            },
            prefix_pts: s.pts as i64,
        });
    }
    Ok(())
}

fn closed_error(err: Error) -> Error {
    if err == Error::Truncated {
        Error::Invalid("short field inside closed box")
    } else {
        err
    }
}

fn header(data: &[u8], start: usize, cap: usize, eof: bool) -> Result<([u8; 4], Range<usize>)> {
    let mut r = Reader(data);
    let size = r.uint(4)?;
    let kind = r.fourcc()?;
    let size = match size {
        0 if eof => data.len(),
        0 => return Err(Error::Truncated),
        1 => r.uint(8)?,
        n => n,
    };
    let header = data.len() - r.0.len();
    if size < header {
        return Err(Error::Invalid("box size"));
    }
    if size > cap - start {
        return Err(Error::Limit);
    }
    Ok((kind, start + header..start + size))
}
