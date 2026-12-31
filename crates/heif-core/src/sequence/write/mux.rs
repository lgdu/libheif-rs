// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{Chunk, Writer, clock, matrix, tables_by, timing_by, words};
use crate::sequence::{
    Error, MAX_PACKET, MAX_SAMPLES, Result, SequenceMovie, SequenceReference,
    movie::{MAX_REFS, MAX_TRACKS},
};

/// Handler for the main member of a visual group. The associated Alpha
/// and depth tracks retain their own auxiliary handlers and track IDs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VisualHandler {
    Picture,
    Video,
}

/// A URI metadata sample. The duration is in the metadata track's own clock.
/// Data can contain arbitrary bytes, including embedded zeros.
#[derive(Clone, Copy, Debug)]
pub struct MetadataSample<'a> {
    pub bytes: &'a [u8],
    pub duration: u32,
}

enum MetadataKind<'a> {
    Uri(&'a str),
    Gpmf,
}

/// Combine one or more visual groups with timed metadata. Add the first
/// visual group with SequenceWriter::finish_into or SequenceEncoder::finish_into.
/// Only that group may provide a still cover. Mixed movies use the msf1 brand.
pub struct SequenceMuxer {
    pub(super) scale: u32,
    pub(super) data: Option<(Writer, usize)>,
    pub(super) tracks: Vec<Track>,
    pub(super) brand: Option<[u8; 4]>,
    pub(super) validate: bool,
}

// Hold only track boxes until finish. References can be added in either
// direction after the track IDs are known. Interleaving can move media offsets at finish.
pub(super) struct Track {
    pub close: [usize; 3],
    pub stco: usize,
    pub annotations: Option<super::annotations::Pending>,
    pub is_depth: bool,
    pub calibration_for: Option<u32>,
    pub length: u64,
    pub header: Writer,
    pub media: Writer,
    pub refs: Vec<SequenceReference>,
}

pub(super) fn header(id: u32, length: u64, width: u16, height: u16) -> Writer {
    track_header(id, length, width, height, 0)
}

pub(super) fn track_header(id: u32, length: u64, width: u16, height: u16, volume: u16) -> Writer {
    let mut out = Writer(Vec::new());
    let tkhd = out.start(b"tkhd");
    clock(&mut out, Some(id), 0, length);
    words(&mut out, &[0, 0, 0, u32::from(volume) << 16]);
    matrix(&mut out);
    words(&mut out, &[u32::from(width) << 16, u32::from(height) << 16]);
    out.end(tkhd);
    out
}

pub(super) fn media_header(
    out: &mut Writer,
    handler: &[u8; 4],
    scale: u32,
    duration: u64,
) -> [usize; 3] {
    let mdia = out.start(b"mdia");
    let mdhd = out.start(b"mdhd");
    clock(out, None, scale, duration);
    out.u32(0x55c40000);
    out.end(mdhd);
    let hdlr = out.start(b"hdlr");
    words(out, &[0, 0]);
    out.0.extend_from_slice(handler);
    out.0.extend_from_slice(&[0; 13]);
    out.end(hdlr);
    let minf = out.start(b"minf");
    if handler == b"soun" {
        out.leaf(b"smhd", &[0; 8]);
    } else if handler == b"meta" {
        out.leaf(b"nmhd", &[0; 4]);
    } else {
        let vmhd = out.start(b"vmhd");
        words(out, &[1, 0, 0]);
        out.end(vmhd);
    }
    let dinf = out.start(b"dinf");
    let dref = out.start(b"dref");
    words(out, &[0, 1]);
    out.leaf(b"url ", &1u32.to_be_bytes());
    out.end(dref);
    out.end(dinf);
    [out.start(b"stbl"), minf, mdia]
}

impl Track {
    // libheif emits one chunk for a contiguous run of one description.
    // Coalesce only after sample annotations have fixed the media offsets.
    // No changes to interleaved or switching layouts, and no copy of mdat.
    fn pack_contiguous(&mut self) -> Result<()> {
        let start = self.close[0] + 8;
        let mut mapping = None;
        let mut sizes = None;
        let mut offsets = None;
        for child in crate::Boxes::new(&self.media.0[start..]) {
            let child = child?;
            let at = start + child.payload_offset;
            let mut r = crate::boxes::Reader(child.payload);
            match &child.kind {
                b"stsc" => {
                    r.take(4)?;
                    if r.uint(4)? != 1 || r.uint(4)? != 1 || r.uint(4)? != 1 {
                        return Ok(());
                    }
                    mapping = Some(at + 12);
                }
                b"stsz" => {
                    r.take(4)?;
                    if r.uint(4)? != 0 {
                        return Ok(());
                    }
                    sizes = Some(r);
                }
                b"stco" => {
                    r.take(4)?;
                    offsets = Some((at, r));
                }
                _ => {}
            }
        }
        let (Some(mapping), Some(mut sizes), Some((at, mut offsets))) = (mapping, sizes, offsets)
        else {
            return Ok(());
        };
        let n = offsets.uint(4)?;
        if n < 2 || sizes.uint(4)? != n {
            return Ok(());
        }
        let mut next = offsets.uint(4)?;
        for _ in 1..n {
            next = next.checked_add(sizes.uint(4)?).ok_or(Error::Limit)?;
            if offsets.uint(4)? != next {
                return Ok(());
            }
        }
        self.media.patch(mapping, n);
        self.media.patch(at - 8, 20);
        self.media.patch(at + 4, 1);
        self.media.0.drain(at + 12..at + 8 + 4 * n);
        for pos in self.close {
            self.media.end(pos);
        }
        Ok(())
    }
}

impl SequenceMuxer {
    pub fn new(movie_timescale: u32) -> Result<Self> {
        if movie_timescale == 0 {
            return Err(Error::Invalid("movie timescale"));
        }
        Ok(Self {
            scale: movie_timescale,
            data: None,
            tracks: Vec::new(),
            brand: None,
            validate: false,
        })
    }

    /// Start a self-contained metadata movie without a visual track.
    pub fn metadata_only(movie_timescale: u32) -> Result<Self> {
        let mut movie = Self::new(movie_timescale)?;
        let mut out = Writer(Vec::new());
        out.leaf(b"ftyp", b"msf1\0\0\0\0msf1isomiso6");
        let mdat = out.start(b"mdat");
        movie.data = Some((out, mdat));
        movie.brand = Some(*b"msf1");
        Ok(movie)
    }

    pub(super) fn next(&self, count: usize) -> Result<u32> {
        if self.tracks.len() + count > MAX_TRACKS {
            return Err(Error::Limit);
        }
        Ok(self.tracks.len() as u32 + 1)
    }

    pub(super) fn movie_ticks(&self, ticks: u64, scale: u32) -> Result<u64> {
        let len = (u128::from(ticks) * u128::from(self.scale)).div_ceil(u128::from(scale));
        if len == 0 || len >= u128::from(u64::MAX) {
            return Err(Error::Limit);
        }
        Ok(len as u64)
    }

    /// Write a self-contained meta/urim track after the first visual track.
    /// No metadata-to-frame count or duration equality is required.
    pub fn add_uri_track(
        &mut self,
        uri: &str,
        timescale: u32,
        samples: &[MetadataSample<'_>],
    ) -> Result<u32> {
        self.add_uri_track_with_plays(uri, timescale, samples, super::SequencePlays::Finite(1))
    }

    /// Repeat the metadata timeline using an edit list, without duplicating samples.
    pub fn add_uri_track_with_plays(
        &mut self,
        uri: &str,
        timescale: u32,
        samples: &[MetadataSample<'_>],
        plays: super::SequencePlays,
    ) -> Result<u32> {
        if uri.is_empty() || uri.contains('\0') {
            return Err(Error::Invalid("metadata URI or timing"));
        }
        if uri.len() > MAX_PACKET {
            return Err(Error::Limit);
        }
        self.metadata_track(MetadataKind::Uri(uri), timescale, samples, plays)
    }

    /// Preserve GoPro GPMF packets opaquely in a timed metadata track.
    /// The gpmd sample entry has a zero reserved word and a local data reference.
    pub fn add_gpmf_track(
        &mut self,
        timescale: u32,
        samples: &[MetadataSample<'_>],
    ) -> Result<u32> {
        self.metadata_track(
            MetadataKind::Gpmf,
            timescale,
            samples,
            super::SequencePlays::Finite(1),
        )
    }

    fn metadata_track(
        &mut self,
        kind: MetadataKind<'_>,
        timescale: u32,
        samples: &[MetadataSample<'_>],
        plays: super::SequencePlays,
    ) -> Result<u32> {
        let id = self.next(1)?;
        if timescale == 0 || samples.is_empty() {
            return Err(Error::Invalid("metadata URI or timing"));
        }
        if samples.len() > MAX_SAMPLES {
            return Err(Error::Limit);
        }
        let mut duration = 0u64;
        let start = self
            .data
            .as_ref()
            .map(|(data, _)| data.0.len())
            .ok_or(Error::Missing("visual track"))?;
        let mut end = start;
        for s in samples {
            if s.bytes.is_empty() || s.duration == 0 {
                return Err(Error::Invalid("metadata sample"));
            }
            if s.bytes.len() > MAX_PACKET || s.bytes.len() > u32::MAX as usize - end {
                return Err(Error::Limit);
            }
            duration += u64::from(s.duration);
            end += s.bytes.len();
        }
        let pass = self.movie_ticks(duration, timescale)?;
        let length = match plays {
            super::SequencePlays::Finite(0) => return Err(Error::Invalid("zero plays")),
            super::SequencePlays::Finite(n) => pass
                .checked_mul(n)
                .filter(|&v| v < u64::MAX)
                .ok_or(Error::Limit)?,
            super::SequencePlays::Infinite => u64::MAX,
        };
        let mut header = header(id, length, 0, 0);
        if length != pass {
            super::SequenceEditList::new(
                self.scale,
                &[crate::SequenceEdit {
                    duration: pass,
                    media_time: Some(0),
                    rate: 65536,
                }],
                None,
            )?
            .write(&mut header, 0, true)?;
        }
        let mut media = Writer(Vec::new());
        let (tag, extra) = match kind {
            MetadataKind::Gpmf => (b"gpmd", 4),
            MetadataKind::Uri(uri) => (b"urim", uri.len() + 13),
        };
        let bound = 512 + extra + 16 * samples.len();
        if bound > u32::MAX as usize - end {
            return Err(Error::Limit);
        }
        media.0.try_reserve_exact(bound).map_err(|_| Error::Limit)?;
        let close = media_header(&mut media, b"meta", timescale, duration);
        let stsd = media.start(b"stsd");
        words(&mut media, &[0, 1]);
        let entry = media.start(tag);
        words(&mut media, &[0, 1]);
        match kind {
            MetadataKind::Uri(uri) => {
                let label = media.start(b"uri ");
                media.u32(0);
                media.0.extend_from_slice(uri.as_bytes());
                media.0.push(0);
                media.end(label);
            }
            MetadataKind::Gpmf => media.u32(0),
        }
        for pos in [entry, stsd] {
            media.end(pos);
        }
        timing_by(&mut media, b"stts", 0, samples, |s| s.duration);
        let mut offset = start as u32;
        let chunks = samples.iter().enumerate().map(move |(i, s)| {
            let chunk = Chunk {
                start: offset,
                len: s.bytes.len() as u32,
                sync: true,
                display: i as u32,
            };
            offset += chunk.len;
            chunk
        });
        let stco = tables_by(&mut media, chunks, &[]);
        for pos in close {
            media.end(pos);
        }
        let (data, _) = self.data.as_mut().ok_or(Error::Missing("visual track"))?;
        data.0.try_reserve(end - start).map_err(|_| Error::Limit)?;
        for s in samples {
            data.0.extend_from_slice(s.bytes);
        }
        self.tracks.push(Track {
            close,
            stco,
            annotations: None,
            is_depth: false,
            calibration_for: None,
            length,
            header,
            media,
            refs: Vec::new(),
        });
        Ok(id)
    }

    /// Attach a single, static [crate::DepthCalibration] to an auxiliary depth
    /// track with a meta/urim track and cdsc reference. This is a libheif-rs
    /// convention. The metadata duration covers the entire edited track.
    pub fn add_depth_calibration(
        &mut self,
        depth_id: u32,
        info: &crate::DepthCalibration,
    ) -> Result<u32> {
        let duration =
            u32::try_from(self.calibration_length(depth_id)?).map_err(|_| Error::Limit)?;
        let data = info.to_sample()?;
        self.calibration_track(
            depth_id,
            crate::DEPTH_CALIBRATION_URI,
            self.scale,
            &[MetadataSample {
                duration,
                bytes: &data,
            }],
        )
    }

    /// Write v2 full snapshots on the edited depth track timeline. The
    /// independent metadata clock must represent the target duration exactly.
    pub fn add_depth_calibration_track(
        &mut self,
        depth_id: u32,
        timescale: u32,
        samples: &[crate::DepthCalibrationSample],
    ) -> Result<u32> {
        let target = self.calibration_length(depth_id)?;
        if samples.len() > MAX_SAMPLES {
            return Err(Error::Limit);
        }
        let ticks = samples.iter().map(|s| u64::from(s.duration)).sum::<u64>();
        if timescale == 0
            || samples.is_empty()
            || u128::from(ticks) * u128::from(self.scale)
                != u128::from(target) * u128::from(timescale)
        {
            return Err(Error::Invalid("depth calibration duration"));
        }
        let mut budget = MAX_PACKET;
        let data = samples
            .iter()
            .map(|s| {
                let bytes = s.to_sample()?;
                budget = budget.checked_sub(bytes.len()).ok_or(Error::Limit)?;
                Ok(bytes)
            })
            .collect::<Result<Vec<_>>>()?;
        let refs = data
            .iter()
            .zip(samples)
            .map(|(bytes, s)| MetadataSample {
                bytes,
                duration: s.duration,
            })
            .collect::<Vec<_>>();
        self.calibration_track(
            depth_id,
            crate::TIMED_DEPTH_CALIBRATION_URI,
            timescale,
            &refs,
        )
    }

    fn calibration_length(&self, depth_id: u32) -> Result<u64> {
        let t = depth_id
            .checked_sub(1)
            .and_then(|i| self.tracks.get(i as usize))
            .filter(|t| t.is_depth)
            .ok_or(Error::Invalid("not a depth track"))?;
        if self
            .tracks
            .iter()
            .any(|t| t.calibration_for == Some(depth_id))
        {
            return Err(Error::Invalid("duplicate depth calibration"));
        }
        Ok(t.length)
    }

    fn calibration_track(
        &mut self,
        depth_id: u32,
        uri: &str,
        scale: u32,
        samples: &[MetadataSample<'_>],
    ) -> Result<u32> {
        let id = self.add_uri_track(uri, scale, samples)?;
        self.add_reference(id, *b"cdsc", depth_id)?;
        self.tracks[id as usize - 1].calibration_for = Some(depth_id);
        Ok(id)
    }

    /// Add a directed reference between existing track IDs. IDs start at
    /// one. Reserved image relationships are checked again at finalization.
    pub fn add_reference(&mut self, from: u32, kind: [u8; 4], target: u32) -> Result<()> {
        let valid = 1..=self.tracks.len() as u32;
        if !valid.contains(&from) || !valid.contains(&target) || from == target {
            return Err(Error::Invalid("track ID"));
        }
        if &kind == b"cdsc" && self.tracks[from as usize - 1].calibration_for.is_some() {
            return Err(Error::Invalid("calibration must have a single target"));
        }
        let refs = &mut self.tracks[from as usize - 1].refs;
        let edge = SequenceReference { kind, target };
        if refs.len() >= MAX_REFS {
            return Err(Error::Limit);
        }
        // A single tref type can contain repeated targets. Image role
        // references, in contrast, require exactly one target.
        if matches!(&kind, b"prem" | b"auxl" | b"thmb") && refs.iter().any(|r| r.kind == kind) {
            return Err(Error::Invalid("duplicate track reference"));
        }
        refs.push(edge);
        self.validate = true;
        Ok(())
    }

    /// Write the movie header using the longest track, including metadata.
    pub fn finish(self) -> Result<Vec<u8>> {
        self.finalize(None, false)
    }

    /// Publish externally allocated track IDs in muxer insertion order.
    /// The C writer allocates a coverage track when its first Alpha frame
    /// arrives, potentially after several other tracks have been opened.
    /// Its IDs therefore need not be contiguous within a visual group.
    pub fn finish_with_track_ids(self, ids: &[u32], unified: bool) -> Result<Vec<u8>> {
        if ids.len() != self.tracks.len()
            || ids
                .iter()
                .enumerate()
                .any(|(i, id)| *id == 0 || ids[..i].contains(id))
        {
            return Err(Error::Invalid("track ID map"));
        }
        self.finalize(Some(ids), unified)
    }

    /// Duration that will be stored in mvhd, in movie ticks, including repetitions.
    /// No duration is available until the first track has been added.
    pub fn movie_duration(&self) -> Option<u64> {
        self.tracks.iter().map(|t| t.length).max()
    }

    fn finalize(mut self, ids: Option<&[u32]>, unified: bool) -> Result<Vec<u8>> {
        let length = self.movie_duration();
        let (mut out, mdat) = self.data.ok_or(Error::Missing("visual track"))?;
        let brand = self.brand.ok_or(Error::Missing("sequence brand"))?;
        out.0[8..12].copy_from_slice(&brand);
        if unified {
            // Use the optional isom compatibility slot in both movie and
            // cover prefixes. No item or chunk offsets change.
            out.0[20..24].copy_from_slice(b"unif");
        }
        out.0[24..28].copy_from_slice(if &brand == b"msf1" { b"iso6" } else { &brand });
        super::annotations::write(&mut out, &mut self.tracks)?;
        if ids.is_some() {
            for track in &mut self.tracks {
                track.pack_contiguous()?;
            }
        }
        out.end(mdat);
        let mut bytes = 128u64;
        for t in &self.tracks {
            bytes +=
                16 + t.header.0.len() as u64 + t.media.0.len() as u64 + 12 * t.refs.len() as u64;
        }
        if bytes > u64::from(u32::MAX) - out.0.len() as u64 {
            return Err(Error::Limit);
        }
        out.0
            .try_reserve_exact(bytes as usize)
            .map_err(|_| Error::Limit)?;
        let movie = out.start(b"moov");
        let mvhd = out.start(b"mvhd");
        clock(
            &mut out,
            None,
            self.scale,
            length.ok_or(Error::Missing("tracks"))?,
        );
        words(&mut out, &[65536, 1 << 24, 0, 0]);
        matrix(&mut out);
        let last = ids
            .and_then(|v| v.iter().max().copied())
            .unwrap_or(self.tracks.len() as u32);
        words(&mut out, &[0, 0, 0, 0, 0, 0, last.saturating_add(1)]);
        out.end(mvhd);
        for (i, mut t) in self.tracks.into_iter().enumerate() {
            if let Some(ids) = ids {
                // Every header starts with the tkhd emitted by track_header.
                // Its two timestamp fields are 64-bit in version one.
                let at = if t.header.0[8] == 1 { 28 } else { 20 };
                t.header.0[at..at + 4].copy_from_slice(&ids[i].to_be_bytes());
                for edge in &mut t.refs {
                    edge.target = ids[edge.target as usize - 1];
                }
            }
            let trak = out.start(b"trak");
            out.0.extend_from_slice(&t.header.0);
            write_references(&mut out, &mut t.refs, ids.is_some());
            out.0.extend_from_slice(&t.media.0);
            out.end(trak);
        }
        out.end(movie);
        if self.validate {
            let dir = SequenceMovie::parse(&out.0)?;
            for t in dir.tracks().iter().filter(|t| t.primary()) {
                if &brand == b"msf1" {
                    crate::sequence::tracks::select::<crate::sequence::VisualEntry<'_>>(
                        &dir,
                        Some(t.id),
                    )?;
                } else if &brand == b"vvis" {
                    dir.vvc_track(t.id)?;
                } else if &brand == b"avcs" {
                    dir.avc_track(t.id)?;
                } else if &brand == b"j2is" {
                    dir.jpeg2000_track(t.id)?;
                } else if &brand == b"jpgs" {
                    dir.jpeg_track(t.id)?;
                } else if &brand == b"avis" {
                    crate::sequence::tracks::select::<super::Av1Entry<'_>>(&dir, Some(t.id))?;
                } else {
                    crate::sequence::tracks::select::<super::HevcEntry<'_>>(&dir, Some(t.id))?;
                }
            }
        }
        Ok(out.0)
    }
}

pub(super) fn write_references(
    out: &mut Writer,
    refs: &mut [SequenceReference],
    insertion_order: bool,
) {
    if refs.is_empty() {
        return;
    }
    let tref = out.start(b"tref");
    if insertion_order {
        // Box_tref groups by first use. Target order and duplicates matter.
        let mut order = std::collections::BTreeMap::new();
        for edge in refs.iter() {
            let rank = order.len();
            order.entry(edge.kind).or_insert(rank);
        }
        refs.sort_by_key(|edge| order[&edge.kind]);
    } else {
        refs.sort_by_key(|edge| edge.kind);
    }
    for group in refs.chunk_by(|a, b| a.kind == b.kind) {
        let pos = out.start(&group[0].kind);
        for edge in group {
            out.u32(edge.target);
        }
        out.end(pos);
    }
    out.end(tref);
}
