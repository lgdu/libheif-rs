// SPDX-License-Identifier: LGPL-3.0-or-later
//! Forward-only fragment export. Keep descriptions and edits in the init
//! segment, put physical samples in decode-time windows on each media clock.
use super::annotations::{FragmentAux, Recovery};
use super::{Error, MAX_PACKET, MAX_SAMPLES, Result, SequenceMuxer, Writer, words};
use crate::sequence::{
    Boxes, Reader, SequenceMovie, SequenceSamples, SequenceTrack, full, optional, required,
    table_optional, table_required,
};
use std::{borrow::Cow, io, iter::Peekable};

mod player;
mod sync;

// Bound the current moof even when a very long target duration was requested.
// With one traf per packet in the worst case the signed trun offsets still fit.
const MAX_RECORDS: usize = 65_536;
const MAX_PAYLOAD: usize = 1 << 30;
const MAX_FRAGMENTS: usize = 65_536;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Cuts {
    Time,
    Visual,
    Player,
    Joint,
}

impl SequenceMuxer {
    /// Finish the in-memory muxer, then split the movie into fragments.
    /// `duration` uses movie ticks. See [SequenceMovie::to_fragmented].
    pub fn finish_fragmented(self, duration: u64) -> Result<Vec<u8>> {
        let file = self.finish()?;
        SequenceMovie::parse(&file)?.to_fragmented(duration)
    }

    /// Finish and split at verified common visual restart points.
    /// See [SequenceMovie::to_sync_fragmented].
    pub fn finish_sync_fragmented(self, duration: u64) -> Result<Vec<u8>> {
        let file = self.finish()?;
        SequenceMovie::parse(&file)?.to_sync_fragmented(duration)
    }
}

impl SequenceMovie<'_> {
    /// Repackage self-contained flat or fragmented tracks without re-encoding.
    /// Existing fragment boundaries and seek indices are discarded.
    /// A positive target duration in movie ticks groups packets by decode
    /// start time, before edits. A fragment need not start at a sync point.
    /// Description changes start a fresh traf. Large fragments can split
    /// earlier, at 65,536 packets or 1 GiB of media. Preserves canonical
    /// still covers, edits, references, compositions and audio/metadata roll groups.
    /// Sample dependency bytes are preserved in the fragment sample flags.
    /// Auxiliary packets are repacked into one span per stream per traf.
    /// Audio entries must satisfy [Self::audio_descriptions]. External data
    /// is unsupported.
    pub fn to_fragmented(&self, duration: u64) -> Result<Vec<u8>> {
        self.collect_fragments(duration, Cuts::Time)
    }

    /// Like [Self::to_fragmented], waiting at least `duration` movie ticks
    /// between cuts. All active visual tracks, including Alpha and depth,
    /// must share a declared, independently decodable start at the same
    /// decode time. This checks packet headers and presentation order, not
    /// full decoder validity. A cut never splits off leading pictures.
    ///
    /// Requires a visual track. Missing common points merge windows. An
    /// unsafe first sample or description switch, or a window exceeding
    /// the packet or byte budget, fails instead of making a dependent cut.
    /// Audio and metadata follow decode time and may still need preroll.
    /// Use [Self::audio_preroll] to resolve signalled audio dependencies.
    pub fn to_sync_fragmented(&self, duration: u64) -> Result<Vec<u8>> {
        self.collect_fragments(duration, Cuts::Visual)
    }

    /// Like [Self::to_sync_fragmented], using unsigned visual composition
    /// offsets for players that apply a second shift to signed trun offsets.
    /// Each visual track gets its own minimum shift and compensating edit.
    /// Keeps DTS, packets, empty edits, rates, repetition and sync boundaries.
    ///
    /// Requires representable u32 offsets. HEVC decode-only markers cannot
    /// be carried by unsigned offsets. Use [Self::to_sync_fragmented] to
    /// retain those markers or the original signed timing fields.
    pub fn to_player_fragmented(&self, duration: u64) -> Result<Vec<u8>> {
        self.collect_fragments(duration, Cuts::Player)
    }

    /// Like [Self::to_sync_fragmented], but each cut must also coincide
    /// with a sync packet on every active audio track. Permit PCM or an
    /// explicit zero roll/prol distance, and veto all nonzero recovery
    /// distances. Unknown compressed audio therefore merges windows.
    /// This checks physical DTS boundaries, before presentation edits.
    pub fn to_joint_sync_fragmented(&self, duration: u64) -> Result<Vec<u8>> {
        self.collect_fragments(duration, Cuts::Joint)
    }

    fn collect_fragments(&self, duration: u64, sync: Cuts) -> Result<Vec<u8>> {
        let mut output = Vec::new();
        let mut fragments = Fragments::new(self, duration, sync)?;
        loop {
            output
                .try_reserve(fragments.header.0.len() + fragments.bytes)
                .map_err(|_| Error::Limit)?;
            for part in fragments.parts() {
                output.extend_from_slice(part);
            }
            if !fragments.advance()? {
                return Ok(output);
            }
        }
    }

    /// Like [Self::to_fragmented], writing to a non-seekable destination.
    /// Payloads are borrowed from the input. The caller handles flushing and
    /// must discard partial output after an error. Container errors have kind
    /// [io::ErrorKind::InvalidData] and preserve the underlying item error.
    pub fn write_fragmented(&self, duration: u64, out: impl io::Write) -> io::Result<()> {
        self.write_fragments(duration, Cuts::Time, out)
    }

    /// Write [Self::to_sync_fragmented] to a non-seekable destination.
    /// As with [Self::write_fragmented], discard partial output on error.
    pub fn write_sync_fragmented(&self, duration: u64, out: impl io::Write) -> io::Result<()> {
        self.write_fragments(duration, Cuts::Visual, out)
    }

    /// Stream [Self::to_player_fragmented]. Discard partial output on error.
    pub fn write_player_fragmented(&self, duration: u64, out: impl io::Write) -> io::Result<()> {
        self.write_fragments(duration, Cuts::Player, out)
    }

    /// Stream [Self::to_joint_sync_fragmented]. Discard partial output on error.
    pub fn write_joint_sync_fragmented(
        &self,
        duration: u64,
        out: impl io::Write,
    ) -> io::Result<()> {
        self.write_fragments(duration, Cuts::Joint, out)
    }

    fn write_fragments(
        &self,
        duration: u64,
        sync: Cuts,
        mut out: impl io::Write,
    ) -> io::Result<()> {
        let invalid = |e| io::Error::new(io::ErrorKind::InvalidData, e);
        let mut fragments = Fragments::new(self, duration, sync).map_err(invalid)?;
        loop {
            for part in fragments.parts() {
                out.write_all(part)?;
            }
            if !fragments.advance().map_err(invalid)? {
                return Ok(());
            }
        }
    }
}

// Both ctts and recovery group maps encode runs of (count, value). Preserve
// the original offset bit pattern including a signed HEVC non-output marker.
struct Runs<'a> {
    input: Cow<'a, [u8]>,
    at: usize,
    left: usize,
    value: u32,
}

impl<'a> Runs<'a> {
    fn new(input: Cow<'a, [u8]>, at: usize) -> Self {
        Self {
            input,
            at,
            left: 0,
            value: 0,
        }
    }

    fn take(&mut self, n: usize) -> Result<(usize, u32)> {
        if self.left == 0 {
            let mut input = Reader(&self.input[self.at..]);
            self.left = input.uint(4)?;
            self.value = input.uint(4)? as u32;
            self.at += 8;
            if self.left == 0 {
                return Err(Error::Invalid("empty sample run"));
            }
        }
        let used = n.min(self.left);
        self.left -= used;
        Ok((used, self.value))
    }
}

// A dependency byte maps directly to bits 27..20 of trun.sample_flags.
// Three is reserved in all fields except the top two bits (is_leading).
fn dependencies<'a>(t: &SequenceTrack<'a>, count: usize) -> Result<&'a [u8]> {
    let Some(table) = table_optional(t.table, b"sdtp")? else {
        return Ok(&[]);
    };
    let data = full(table)?.0;
    if data.len() != count
        || data
            .iter()
            .any(|v| v & 0x30 == 0x30 || v & 12 == 12 || v & 3 == 3)
    {
        return Err(Error::Invalid("sample dependency table"));
    }
    Ok(data)
}

struct Header {
    flags: Option<u32>,
    composition: Option<(u8, u32)>,
}

impl Header {
    fn timing(&self) -> u32 {
        self.composition
            .map_or(0, |(v, _)| (u32::from(v) << 24) | 0x800)
    }
}

type Headers<'a> = Peekable<Box<dyn Iterator<Item = Header> + 'a>>;

// Iterate the original physical fields alongside normalized samples. A
// hybrid prefix can use a different ctts version from a following trun.
fn headers<'a>(t: &SequenceTrack<'a>) -> Result<Headers<'a>> {
    let mut sizes = full(table_required(t.table, b"stsz")?)?;
    sizes.take(4)?;
    let count = sizes.uint(4)?;
    let dependencies = dependencies(t, count)?;
    let mut composition = if let Some(bytes) = table_optional(t.table, b"ctts")? {
        let mut data = Reader(bytes);
        let (version, _) = data.full(1, 0)?;
        data.take(4)?;
        Some((version, Runs::new(Cow::Borrowed(data.0), 0)))
    } else {
        None
    };
    let initial = (0..count).map(move |i| Header {
        flags: dependencies.get(i).map(|&v| u32::from(v) << 20),
        composition: composition
            .as_mut()
            .map(|(v, runs)| (*v, runs.take(1).expect("validated composition table").1)),
    });
    let tail = t.fragment_headers().map(|(flags, composition)| Header {
        flags: Some(flags),
        composition,
    });
    let iter: Box<dyn Iterator<Item = Header> + 'a> = Box::new(initial.chain(tail));
    Ok(iter.peekable())
}

struct Group<'a> {
    descriptions: Cow<'a, [u8]>,
    kind: [u8; 4],
    runs: Runs<'a>,
}

struct Track<'a> {
    id: u32,
    timescale: u32,
    units: u128,
    samples: Peekable<SequenceSamples<'a>>,
    headers: Headers<'a>,
    timing: player::Timing,
    recovery: Vec<Group<'a>>,
    aux: FragmentAux<'a>,
}

impl<'a> Track<'a> {
    fn new(
        movie: &SequenceMovie<'a>,
        t: &SequenceTrack<'a>,
        duration: u64,
        samples: SequenceSamples<'a>,
        player: bool,
    ) -> Result<Self> {
        if t.descriptions()
            .iter()
            .any(|e| matches!(&e.kind, b"enca" | b"encv"))
        {
            return Err(Error::Unsupported("encrypted sequence"));
        }
        if &t.handler == b"soun" {
            movie.audio_descriptions(t.id)?;
        }
        let groups = Recovery::copy(t, samples.len(), movie.is_fragmented())?;
        if !groups.is_empty() && !matches!(&t.handler, b"soun" | b"meta") {
            return Err(Error::Unsupported("non-audio fragment recovery"));
        }
        let mut recovery = Vec::new();
        for group in groups {
            let kind = full(&group.runs)?.fourcc()?;
            recovery.push(Group {
                kind,
                descriptions: group.descriptions,
                runs: Runs::new(group.runs, 12),
            });
        }
        let aux = FragmentAux::new(movie, t, samples.len())?;
        let timing = if player {
            player::Timing::plan(t, &samples)?
        } else {
            player::Timing::default()
        };
        Ok(Self {
            id: t.id,
            timescale: t.timescale,
            units: u128::from(duration) * u128::from(t.timescale),
            headers: timing.apply(headers(t)?),
            timing,
            samples: samples.peekable(),
            recovery,
            aux,
        })
    }

    fn bucket(&mut self, scale: u32) -> Option<u128> {
        let s = self.samples.peek()?;
        Some(u128::from(s.dts) * u128::from(scale) / self.units)
    }
}

#[derive(Clone, Copy)]
enum Window {
    Bucket(u128),
    Sync { end: Option<u64>, timescale: u32 },
}

impl Window {
    fn contains(self, track: &mut Track<'_>, scale: u32) -> bool {
        match self {
            Self::Bucket(bucket) => track.bucket(scale) == Some(bucket),
            Self::Sync { end, timescale } => track.samples.peek().is_some_and(|s| {
                end.is_none_or(|dts| {
                    u128::from(s.dts) * u128::from(timescale)
                        < u128::from(dts) * u128::from(track.timescale)
                })
            }),
        }
    }
}

struct Fragments<'a> {
    header: Writer,
    payload_at: usize,
    packets: Vec<&'a [u8]>,
    bytes: usize,
    tracks: Vec<Track<'a>>,
    sync: Option<sync::Plan>,
    scale: u32,
    number: usize,
    max_fragments: usize,
    runs: usize,
    patches: Vec<(usize, usize)>,
}

impl<'a> Fragments<'a> {
    fn new(movie: &SequenceMovie<'a>, duration: u64, sync: Cuts) -> Result<Self> {
        if duration == 0 {
            return Err(Error::Invalid("fragment duration"));
        }
        let mut header = Writer(Vec::new());
        let samples = movie
            .tracks()
            .iter()
            .map(|t| movie.sample_iter(t.id))
            .collect::<Result<Vec<_>>>()?;
        let player = sync == Cuts::Player;
        let sync = (sync != Cuts::Time)
            .then(|| sync::plan(movie, &samples, duration, sync == Cuts::Joint))
            .transpose()?;
        let mut tracks = Vec::new();
        for (t, iter) in movie.tracks().iter().zip(samples) {
            tracks.push(Track::new(movie, t, duration, iter, player)?);
        }
        let cover = init(movie, &mut header, &tracks)?;
        Ok(Self {
            sync,
            payload_at: cover.at,
            header,
            tracks,
            scale: movie.timescale,
            packets: cover.parts,
            bytes: cover.bytes,
            number: 0,
            max_fragments: MAX_FRAGMENTS - usize::from(cover.bytes != 0),
            runs: 0,
            patches: Vec::new(),
        })
    }

    // In the init segment a still cover, if present, precedes moov. In all
    // other segments the media follows moof. Borrow the payload in both cases.
    fn parts(&self) -> impl Iterator<Item = &[u8]> {
        let (start, end) = self.header.0.split_at(self.payload_at);
        std::iter::once(start)
            .chain(self.packets.iter().copied())
            .chain(std::iter::once(end))
    }

    fn advance(&mut self) -> Result<bool> {
        let Some(bucket) = self
            .tracks
            .iter_mut()
            .filter_map(|t| t.bucket(self.scale))
            .min()
        else {
            return Ok(false);
        };
        let window = match &self.sync {
            Some(plan) => Window::Sync {
                end: plan.cuts.get(self.number).copied(),
                timescale: plan.timescale,
            },
            None => Window::Bucket(bucket),
        };
        if self.number >= self.max_fragments {
            return Err(Error::Limit);
        }
        self.number += 1;
        self.packets.clear();
        self.patches.clear();
        self.bytes = 0;
        let mut records = 0;
        let w = &mut self.header;
        w.0.clear();
        let moof = w.start(b"moof");
        let mfhd = w.start(b"mfhd");
        words(w, &[0, self.number as u32]);
        w.end(mfhd);
        for t in &mut self.tracks {
            while window.contains(t, self.scale)
                && records < MAX_RECORDS
                && t.samples
                    .peek()
                    .is_some_and(|s| s.bytes.len() + t.aux.next_bytes() <= MAX_PAYLOAD - self.bytes)
            {
                self.runs += 1;
                if self.runs > MAX_SAMPLES {
                    return Err(Error::Limit);
                }
                let first = *t.samples.peek().ok_or(Error::Missing("fragment sample"))?;
                let traf = w.start(b"traf");
                let tfhd = w.start(b"tfhd");
                // default-base-is-moof and an explicit one-based description
                words(w, &[0x020002, t.id, first.description_index]);
                w.end(tfhd);
                let tfdt = w.start(b"tfdt");
                w.u32(1 << 24);
                w.0.extend(first.dts.to_be_bytes());
                w.end(tfdt);
                let trun = w.start(b"trun");
                let timing = t
                    .headers
                    .peek()
                    .ok_or(Error::Missing("fragment header"))?
                    .timing();
                // data_offset, duration, size, sample_flags, optional cto
                words(w, &[0x701 | timing, 0, 0]);
                self.patches.push((trun + 16, self.bytes));
                let before = self.packets.len();
                while window.contains(t, self.scale)
                    && records < MAX_RECORDS
                    && t.headers.peek().is_some_and(|h| h.timing() == timing)
                {
                    let Some(s) = t.samples.next_if(|s| {
                        s.description_index == first.description_index
                            && s.bytes.len() + t.aux.next_bytes() <= MAX_PAYLOAD - self.bytes
                    }) else {
                        break;
                    };
                    let h = t.headers.next().ok_or(Error::Missing("fragment header"))?;
                    let flags =
                        h.flags
                            .unwrap_or(if s.is_sync { 0x0200_0000 } else { 0x0100_0000 })
                            | (u32::from(!s.is_sync) << 16);
                    words(w, &[s.decode_duration, s.bytes.len() as u32, flags]);
                    if let Some((_, offset)) = h.composition {
                        w.u32(offset);
                    }
                    self.packets.push(s.bytes);
                    records += 1;
                    self.bytes += s.bytes.len() + t.aux.advance();
                }
                let count = self.packets.len() - before;
                w.patch(trun + 12, count);
                w.end(trun);
                self.runs +=
                    t.aux
                        .emit(count, w, &mut self.packets, &mut self.patches, self.bytes)?;
                if self.runs > MAX_SAMPLES {
                    return Err(Error::Limit);
                }
                for Group { kind, runs, .. } in &mut t.recovery {
                    let mut count = count;
                    let map = w.start(b"sbgp");
                    w.u32(0);
                    w.0.extend(*kind);
                    w.u32(0);
                    let mut entries = 0;
                    while count > 0 {
                        let (n, value) = runs.take(count)?;
                        // In traf, higher indices refer to a fragment-local
                        // sgpd, not the description kept in the movie.
                        if value > u32::from(u16::MAX) {
                            return Err(Error::Unsupported("fragment recovery index"));
                        }
                        words(w, &[n as u32, value]);
                        entries += 1;
                        count -= n;
                    }
                    w.patch(map + 16, entries);
                    w.end(map);
                }
                w.end(traf);
            }
            if self.sync.is_some() && window.contains(t, self.scale) {
                // Never turn a budget split into an unverified restart.
                return Err(Error::Limit);
            }
        }
        w.end(moof);
        let start = w.0.len() + 8;
        for &(at, offset) in &self.patches {
            w.patch(at, start + offset);
        }
        w.u32((8 + self.bytes) as u32);
        w.0.extend(b"mdat");
        self.payload_at = w.0.len();
        Ok(true)
    }
}

// Gather only the cover extents in item order. Keep them borrowed even
// across multiple media boxes. Unreferenced gaps and movie samples must
// never be copied into the initialization segment.
struct Cover<'a> {
    at: usize,
    bytes: usize,
    parts: Vec<&'a [u8]>,
}

fn address(w: &mut Writer, at: usize, width: usize, value: usize) {
    debug_assert!(matches!(width, 4 | 8) && value <= u32::MAX as usize);
    let b = (value as u64).to_be_bytes();
    w.0[at..at + width].copy_from_slice(&b[8 - width..]);
}

fn cover_meta<'a>(movie: &SequenceMovie<'a>, w: &mut Writer, meta: &[u8]) -> Result<Cover<'a>> {
    if meta.len() > MAX_PACKET {
        return Err(Error::Limit);
    }
    let mut iloc = None;
    for entry in Boxes::new(full(meta)?.0) {
        let b = entry?;
        if &b.kind == b"iloc" && iloc.replace(b).is_some() {
            return Err(Error::Invalid("duplicate cover locations"));
        }
    }
    let b = iloc.ok_or(Error::Missing("cover locations"))?;
    let mut loc = Reader(b.payload);
    let (version, _) = loc.full(2, 0)?;
    let fields = loc.uint(2)?;
    let (relative, length, base) = (fields >> 12, (fields >> 8) & 15, (fields >> 4) & 15);
    if !matches!(relative, 0 | 4 | 8)
        || !matches!(base, 0 | 4 | 8)
        || !matches!(length, 4 | 8)
        || (relative == 0 && base == 0)
        || fields & 15 != 0
    {
        return Err(Error::Unsupported("fragment cover locations"));
    }
    let id_size = if version == 2 { 4 } else { 2 };
    let count = loc.uint(id_size)?;
    if count == 0 {
        return Err(Error::Invalid("empty cover locations"));
    }
    if count > crate::item::MAX_ITEMS {
        return Err(Error::Limit);
    }
    let loc_end = w.0.len() + 12 + b.payload_offset + b.payload.len();
    w.leaf(b"meta", meta);
    let mut cover = Cover {
        at: w.0.len() + 8,
        bytes: 0,
        parts: Vec::new(),
    };
    for _ in 0..count {
        loc.take(id_size)?;
        if version != 0 && loc.uint(2)? != 0 {
            return Err(Error::Unsupported("non-file cover construction"));
        }
        if loc.uint(2)? != 0 {
            return Err(Error::Unsupported("external cover data"));
        }
        let base_at = loc_end - loc.0.len();
        let origin = loc.uint(base)?;
        let extents = loc.uint(2)?;
        if extents == 0 || (relative == 0 && extents > 1) {
            return Err(Error::Unsupported("fragment cover extent count"));
        }
        if cover.parts.len() + extents > MAX_RECORDS {
            return Err(Error::Limit);
        }
        let item = cover.bytes;
        if base != 0 {
            address(w, base_at, base, cover.at + item);
        }
        for _ in 0..extents {
            let extent_at = loc_end - loc.0.len();
            let start = origin
                .checked_add(loc.uint(relative)?)
                .ok_or(Error::Limit)?;
            let size = loc.uint(length)?;
            let end = start.checked_add(size).ok_or(Error::Limit)?;
            let i = movie.media.partition_point(|m| m.end <= start);
            if size == 0
                || !movie
                    .media
                    .get(i)
                    .is_some_and(|m| m.start <= start && end <= m.end)
            {
                return Err(Error::Invalid("fragment cover extent"));
            }
            if size > MAX_PACKET - cover.bytes {
                return Err(Error::Limit);
            }
            if relative != 0 {
                let value = if base == 0 {
                    cover.at + cover.bytes
                } else {
                    cover.bytes - item
                };
                address(w, extent_at, relative, value);
            }
            cover.parts.push(&movie.file[start..end]);
            cover.bytes += size;
        }
    }
    loc.end()?;
    w.u32((8 + cover.bytes) as u32);
    w.0.extend(b"mdat");
    Ok(cover)
}

fn check_moof(payload: &[u8]) -> Result<()> {
    for child in Boxes::new(payload) {
        let child = child?;
        match &child.kind {
            b"mfhd" | b"free" => (),
            b"traf" => {
                for b in Boxes::new(child.payload) {
                    if !matches!(
                        &b?.kind,
                        b"tfhd"
                            | b"tfdt"
                            | b"trun"
                            | b"saiz"
                            | b"saio"
                            | b"sgpd"
                            | b"sbgp"
                            | b"free"
                    ) {
                        return Err(Error::Unsupported("track fragment extension"));
                    }
                }
            }
            _ => return Err(Error::Unsupported("movie fragment extension")),
        }
    }
    Ok(())
}

fn init<'a>(movie: &SequenceMovie<'a>, w: &mut Writer, tracks: &[Track<'_>]) -> Result<Cover<'a>> {
    let file = movie.file;
    let movie_data = required(file, b"moov")?;
    let extends = optional(movie_data, b"mvex")?.is_some();
    for b in Boxes::new(file) {
        let b = b?;
        match &b.kind {
            b"ftyp" | b"moov" | b"meta" | b"mdat" | b"free" | b"skip" | b"wide" => (),
            b"moof" => check_moof(b.payload)?,
            b"sidx" | b"mfra" | b"styp" if movie.is_fragmented() => (),
            // With mvex but no subsequent fragments, FFmpeg may close the
            // file with an empty mfra. Do not silently drop nonempty indices.
            b"mfra" if extends && b.payload == b"\0\0\0\x10mfro\0\0\0\0\0\0\0\x18" => (),
            _ => return Err(Error::Unsupported("fragment file layout")),
        }
    }
    let brands = required(file, b"ftyp")?;
    let cover = optional(file, b"meta")?;
    let pos = w.start(b"ftyp");
    w.0.extend_from_slice(brands);
    if !brands[8..].chunks_exact(4).any(|v| v == b"iso6") {
        if brands.len() >= 8 + crate::MAX_BRANDS * 4 {
            return Err(Error::Limit);
        }
        w.0.extend(b"iso6");
    }
    w.end(pos);
    let payload = if let Some(meta) = cover {
        cover_meta(movie, w, meta)?
    } else {
        Cover {
            at: w.0.len(),
            bytes: 0,
            parts: Vec::new(),
        }
    };
    if movie_data.len() > MAX_PACKET {
        return Err(Error::Limit);
    }
    let moov = w.start(b"moov");
    init_children(
        movie,
        tracks,
        w,
        movie_data,
        &[b"trak", b"mdia", b"minf", b"stbl"],
        0,
    )?;
    let mvex = w.start(b"mvex");
    for t in movie.tracks() {
        let trex = w.start(b"trex");
        words(w, &[0, t.id, 1, 0, 0, 0]);
        w.end(trex);
    }
    w.end(mvex);
    w.end(moov);
    Ok(payload)
}

// The path has a fixed depth. Exclude stale offsets and per-sample tables
// even when nested alongside an otherwise valid sample description.
fn init_children(
    movie: &SequenceMovie<'_>,
    tracks: &[Track<'_>],
    w: &mut Writer,
    bytes: &[u8],
    path: &[&[u8; 4]],
    mut index: usize,
) -> Result<()> {
    let file = movie.file;
    let Some((&target, rest)) = path.split_first() else {
        for entry in Boxes::new(bytes) {
            let b = entry?;
            match &b.kind {
                b"stsd" => w.leaf(&b.kind, b.payload),
                b"sgpd" => (),
                b"stts" | b"stsc" | b"stsz" | b"stco" | b"co64" | b"stss" | b"ctts" | b"cslg"
                | b"sbgp" | b"sdtp" | b"saiz" | b"saio" | b"free" => {}
                _ => return Err(Error::Unsupported("fragment sample table extension")),
            }
        }
        for group in &tracks[index].recovery {
            w.leaf(b"sgpd", &group.descriptions);
        }
        w.leaf(b"stts", &[0; 8]);
        w.leaf(b"stsc", &[0; 8]);
        w.leaf(b"stsz", &[0; 12]);
        w.leaf(b"stco", &[0; 8]);
        return Ok(());
    };
    let adjust = target == b"mdia" && tracks[index].timing.shift != 0;
    let add_edit = adjust && optional(bytes, b"edts")?.is_none();
    for entry in Boxes::new(bytes) {
        let b = entry?;
        if &b.kind == target {
            let start = w.start(&b.kind);
            init_children(movie, tracks, w, b.payload, rest, index)?;
            if target == b"trak" {
                index += 1;
            }
            w.end(start);
        } else {
            match &b.kind {
                b"mvex" if target == b"trak" => {
                    for entry in Boxes::new(b.payload) {
                        if !matches!(&entry?.kind, b"trex" | b"mehd" | b"free") {
                            return Err(Error::Unsupported("movie extends extension"));
                        }
                    }
                }
                b"mvhd" | b"tkhd" | b"mdhd" if movie.is_fragmented() => {
                    // Hybrid headers can describe only the initial samples.
                    // Resolve them once against the complete physical track.
                    let n = match &b.kind {
                        b"mvhd" if target == b"trak" => movie.duration,
                        b"mdhd" if target == b"minf" => movie.tracks()[index].duration,
                        b"tkhd" if target == b"mdia" => {
                            let t = &movie.tracks()[index];
                            if t.open_edit { 0 } else { t.track_duration }
                        }
                        _ => return Err(Error::Invalid("misplaced duration header")),
                    };
                    let width = if b.payload.first() == Some(&1) { 8 } else { 4 };
                    let off = 8 + width * 2 + usize::from(&b.kind == b"tkhd") * 4;
                    if off + width > b.payload.len() {
                        return Err(Error::Truncated);
                    }
                    let at = w.0.len() + 8 + off;
                    w.leaf(&b.kind, b.payload);
                    let duration = if width == 4 && n >= u64::from(u32::MAX) {
                        0
                    } else {
                        n
                    };
                    w.0[at..at + width].copy_from_slice(&duration.to_be_bytes()[8 - width..]);
                }
                b"edts" if adjust => {
                    tracks[index]
                        .timing
                        .edits(w, movie, index, Some(b.payload))?;
                }
                b"mvhd" | b"tkhd" | b"edts" | b"mdhd" | b"hdlr" | b"tref" | b"vmhd" | b"smhd"
                | b"nmhd" | b"dinf" | b"udta" | b"iods" | b"tapt" => {
                    w.leaf(&b.kind, b.payload);
                }
                b"meta" if target == b"mdia" => {
                    // Even a track-level GIMI ID can point into the old mdat.
                    // Repack local items into idat before removing that mdat.
                    use crate::item::annotations::{repack_track, track_id};
                    let id = track_id(file, b.payload)?;
                    repack_track(file, b.payload, id.as_deref(), w)?;
                    if w.0.len() > MAX_PACKET {
                        return Err(Error::Limit);
                    }
                }
                b"free" => {}
                _ => return Err(Error::Unsupported("fragment movie extension")),
            }
            if add_edit && &b.kind == b"tkhd" {
                tracks[index].timing.edits(w, movie, index, None)?;
            }
        }
    }
    Ok(())
}
