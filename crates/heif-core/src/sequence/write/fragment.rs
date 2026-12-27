// SPDX-License-Identifier: LGPL-3.0-or-later
//! Forward-only fragment export. Keep descriptions and edits in the init
//! segment, put physical samples in decode-time windows on each media clock.
use super::annotations::FragmentAux;
use super::{Error, MAX_PACKET, MAX_SAMPLES, Result, SequenceMuxer, Writer, audio, words};
use crate::sequence::{
    Boxes, Reader, SequenceMovie, SequenceSamples, SequenceTrack, full, optional, required,
    table_optional,
};
use std::{io, iter::Peekable};

mod sync;

// Bound the current moof even when a very long target duration was requested.
// With one traf per packet in the worst case the signed trun offsets still fit.
const MAX_RECORDS: usize = 65_536;
const MAX_PAYLOAD: usize = 1 << 30;
const MAX_FRAGMENTS: usize = 65_536;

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
    /// Repackage self-contained, non-fragmented tracks without re-encoding.
    /// A positive target duration in movie ticks groups packets by decode
    /// start time, before edits. A fragment need not start at a sync point.
    /// Description changes start a fresh traf. Large fragments can split
    /// earlier, at 65,536 packets or 1 GiB of media. Preserves canonical
    /// still covers, edits, references, compositions and audio roll groups.
    /// Sample dependency bytes are preserved in the fragment sample flags.
    /// Auxiliary packets are repacked into one span per stream per traf.
    /// Audio entries must satisfy [Self::audio_descriptions]. External data
    /// is unsupported.
    pub fn to_fragmented(&self, duration: u64) -> Result<Vec<u8>> {
        self.collect_fragments(duration, false)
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
    pub fn to_sync_fragmented(&self, duration: u64) -> Result<Vec<u8>> {
        self.collect_fragments(duration, true)
    }

    fn collect_fragments(&self, duration: u64, sync: bool) -> Result<Vec<u8>> {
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
        self.write_fragments(duration, false, out)
    }

    /// Write [Self::to_sync_fragmented] to a non-seekable destination.
    /// As with [Self::write_fragmented], discard partial output on error.
    pub fn write_sync_fragmented(&self, duration: u64, out: impl io::Write) -> io::Result<()> {
        self.write_fragments(duration, true, out)
    }

    fn write_fragments(
        &self,
        duration: u64,
        sync: bool,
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
    input: Reader<'a>,
    left: usize,
    value: u32,
}

impl<'a> Runs<'a> {
    fn new(records: &'a [u8]) -> Self {
        Self {
            input: Reader(records),
            left: 0,
            value: 0,
        }
    }

    fn take(&mut self, n: usize) -> Result<(usize, u32)> {
        if self.left == 0 {
            self.left = self.input.uint(4)?;
            self.value = self.input.uint(4)? as u32;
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

struct Track<'a> {
    id: u32,
    timescale: u32,
    units: u128,
    samples: Peekable<SequenceSamples<'a>>,
    dependencies: std::slice::Iter<'a, u8>,
    composition: Option<(u8, Runs<'a>)>,
    recovery: Option<([u8; 4], Runs<'a>)>,
    aux: FragmentAux<'a>,
}

impl<'a> Track<'a> {
    fn new(
        movie: &SequenceMovie<'a>,
        t: &SequenceTrack<'a>,
        duration: u64,
        samples: SequenceSamples<'a>,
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
        let composition = if let Some(bytes) = table_optional(t.table, b"ctts")? {
            // Already validated by the physical sample index.
            let mut data = Reader(bytes);
            let (version, _) = data.full(1, 0)?;
            data.take(4)?;
            Some((version, Runs::new(data.0)))
        } else {
            None
        };
        let recovery = if let Some(bytes) = table_optional(t.table, b"sbgp")? {
            if &t.handler != b"soun" {
                return Err(Error::Unsupported("fragment sample groups"));
            }
            audio::validate_recovery(t, samples.len())?;
            let mut data = full(bytes)?;
            let kind = data.fourcc()?;
            data.take(4)?;
            Some((kind, Runs::new(data.0)))
        } else {
            if table_optional(t.table, b"sgpd")?.is_some() {
                return Err(Error::Unsupported("fragment group descriptions"));
            }
            None
        };
        Ok(Self {
            id: t.id,
            timescale: t.timescale,
            units: u128::from(duration) * u128::from(t.timescale),
            dependencies: dependencies(t, samples.len())?.iter(),
            samples: samples.peekable(),
            composition,
            recovery,
            aux: FragmentAux::new(movie, t)?,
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
    fn new(movie: &SequenceMovie<'a>, duration: u64, sync: bool) -> Result<Self> {
        if duration == 0 {
            return Err(Error::Invalid("fragment duration"));
        }
        let mut header = Writer(Vec::new());
        let cover = init(movie, &mut header)?;
        let samples = movie
            .tracks()
            .iter()
            .map(|t| movie.sample_iter(t.id))
            .collect::<Result<Vec<_>>>()?;
        let sync = sync
            .then(|| sync::plan(movie, &samples, duration))
            .transpose()?;
        let mut tracks = Vec::new();
        for (t, iter) in movie.tracks().iter().zip(samples) {
            tracks.push(Track::new(movie, t, duration, iter)?);
        }
        Ok(Self {
            sync,
            payload_at: cover.map_or(header.0.len(), |(at, _)| at),
            header,
            tracks,
            scale: movie.timescale,
            packets: cover.into_iter().map(|(_, data)| data).collect(),
            bytes: cover.map_or(0, |(_, data)| data.len()),
            number: 0,
            max_fragments: MAX_FRAGMENTS - usize::from(cover.is_some()),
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
                    .composition
                    .as_ref()
                    .map_or(0, |(v, _)| (u32::from(*v) << 24) | 0x800);
                // data_offset, duration, size, sample_flags, optional cto
                words(w, &[0x701 | timing, 0, 0]);
                self.patches.push((trun + 16, self.bytes));
                let before = self.packets.len();
                while window.contains(t, self.scale) && records < MAX_RECORDS {
                    let Some(s) = t.samples.next_if(|s| {
                        s.description_index == first.description_index
                            && s.bytes.len() + t.aux.next_bytes() <= MAX_PAYLOAD - self.bytes
                    }) else {
                        break;
                    };
                    let dependency = t.dependencies.next().copied().unwrap_or(if s.is_sync {
                        0x20
                    } else {
                        0x10
                    });
                    let flags = (u32::from(dependency) << 20) | (u32::from(!s.is_sync) << 16);
                    words(w, &[s.decode_duration, s.bytes.len() as u32, flags]);
                    if let Some((_, offsets)) = &mut t.composition {
                        w.u32(offsets.take(1)?.1);
                    }
                    self.packets.push(s.bytes);
                    records += 1;
                    self.bytes += s.bytes.len() + t.aux.advance();
                }
                let mut count = self.packets.len() - before;
                w.patch(trun + 12, count);
                w.end(trun);
                self.runs +=
                    t.aux
                        .emit(count, w, &mut self.packets, &mut self.patches, self.bytes)?;
                if self.runs > MAX_SAMPLES {
                    return Err(Error::Limit);
                }
                if let Some((kind, runs)) = &mut t.recovery {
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

// A canonical SequenceCover occupies a contiguous prefix of one mdat.
// Adding iso6 to ftyp can move the cover, including on movies that already
// use every reserved brand slot. Relocate iloc while keeping the packet
// data borrowed and excluding the old movie samples.
fn cover_meta(w: &mut Writer, meta: &[u8], start: usize, end: usize) -> Result<usize> {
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
    let (version, _) = loc.full(1, 0)?;
    // Some writers store the entire address in the 32-bit base field
    // and omit extent_offset. Preserve the original iloc layout.
    let (base, relative) = match loc.uint(2)? {
        0x4440 => (true, true),
        0x4400 => (false, true),
        0x0440 => (true, false),
        _ => return Err(Error::Unsupported("fragment cover locations")),
    };
    let count = loc.uint(2)?;
    if count == 0 {
        return Err(Error::Invalid("empty cover locations"));
    }
    // payload_offset is relative to the children after the meta FullBox.
    let loc_end = w.0.len() + 12 + b.payload_offset + b.payload.len();
    w.leaf(b"meta", meta);
    let new_start = w.0.len() + 8;
    let mut offset = start;
    for _ in 0..count {
        loc.take(2)?;
        if version == 1 && loc.uint(2)? != 0 {
            return Err(Error::Unsupported("non-file cover construction"));
        }
        if loc.uint(2)? != 0 {
            return Err(Error::Unsupported("external cover data"));
        }
        let base_at = loc_end - loc.0.len();
        let origin = if base { loc.uint(4)? } else { 0 };
        let extents = loc.uint(2)?;
        let extent_at = loc_end - loc.0.len();
        let displacement = if relative { loc.uint(4)? } else { 0 };
        if extents != 1 || origin.checked_add(displacement) != Some(offset) {
            return Err(Error::Unsupported("non-contiguous cover extents"));
        }
        let length = loc.uint(4)?;
        if length == 0 || length > end - offset {
            return Err(Error::Invalid("fragment cover extent"));
        }
        let target = new_start + (offset - start);
        if base {
            w.patch(base_at, target);
            if relative {
                w.patch(extent_at, 0);
            }
        } else {
            w.patch(extent_at, target);
        }
        offset += length;
        if offset - start > MAX_PACKET {
            return Err(Error::Limit);
        }
    }
    loc.end()?;
    Ok(offset)
}

fn init<'a>(movie: &SequenceMovie<'a>, w: &mut Writer) -> Result<Option<(usize, &'a [u8])>> {
    if movie.is_fragmented() {
        return Err(Error::Unsupported("refragmenting a movie"));
    }
    let file = movie.file;
    for b in Boxes::new(file) {
        if !matches!(
            &b?.kind,
            b"ftyp" | b"moov" | b"meta" | b"mdat" | b"free" | b"skip" | b"wide"
        ) {
            return Err(Error::Unsupported("fragment file layout"));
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
        let [media] = movie.media.as_slice() else {
            return Err(Error::Unsupported("fragment cover media"));
        };
        let end = cover_meta(w, meta, media.start, media.end)?;
        let data = &file[media.start..end];
        w.u32((8 + data.len()) as u32);
        w.0.extend(b"mdat");
        Some((w.0.len(), data))
    } else {
        None
    };
    let movie_data = required(file, b"moov")?;
    if movie_data.len() > MAX_PACKET {
        return Err(Error::Limit);
    }
    let moov = w.start(b"moov");
    init_children(file, w, movie_data, &[b"trak", b"mdia", b"minf", b"stbl"])?;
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
fn init_children(file: &[u8], w: &mut Writer, bytes: &[u8], path: &[&[u8; 4]]) -> Result<()> {
    let Some((&target, rest)) = path.split_first() else {
        for entry in Boxes::new(bytes) {
            let b = entry?;
            match &b.kind {
                b"stsd" | b"sgpd" => w.leaf(&b.kind, b.payload),
                b"stts" | b"stsc" | b"stsz" | b"stco" | b"co64" | b"stss" | b"ctts" | b"cslg"
                | b"sbgp" | b"sdtp" | b"saiz" | b"saio" | b"free" => {}
                _ => return Err(Error::Unsupported("fragment sample table extension")),
            }
        }
        w.leaf(b"stts", &[0; 8]);
        w.leaf(b"stsc", &[0; 8]);
        w.leaf(b"stsz", &[0; 12]);
        w.leaf(b"stco", &[0; 8]);
        return Ok(());
    };
    for entry in Boxes::new(bytes) {
        let b = entry?;
        if &b.kind == target {
            let start = w.start(&b.kind);
            init_children(file, w, b.payload, rest)?;
            w.end(start);
        } else {
            match &b.kind {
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
        }
    }
    Ok(())
}
