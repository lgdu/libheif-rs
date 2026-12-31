// SPDX-License-Identifier: LGPL-3.0-or-later
//! Movie directory. Index only the samples explicitly requested by the caller.
use super::{
    Boxes, Error, FileType, Range, Reader, Result, SequenceSample, clock, full, index, only,
    optional, required, set, table_optional, table_required, tracks::header,
};

mod fragments;
mod legacy;
pub(super) use fragments::FragmentSamples;
pub use fragments::{
    FragmentCheckpoint, FragmentPacket, FragmentPacketCheckpoint, FragmentReader, FragmentStatus,
    FragmentWindow,
};
use std::sync::Arc;

pub(super) const MAX_TRACKS: usize = 32;
pub(super) const MAX_REFS: usize = 1024;

/// One directed edge of a track reference box. Targets are always real IDs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SequenceReference {
    pub kind: [u8; 4],
    pub target: u32,
}

/// One sample description. The optional URI identifies the metadata format,
/// never an external data source.
#[derive(Clone, Copy, Debug)]
pub struct SequenceEntry<'a> {
    pub kind: [u8; 4],
    pub uri: Option<&'a str>,
}

/// A track in file order. Track duration uses the movie clock, while
/// `duration` and raw sample times use this track's own media clock.
#[derive(Debug)]
pub struct SequenceTrack<'a> {
    pub id: u32,
    pub handler: [u8; 4],
    pub enabled: bool,
    /// Coded canvas in pixels. Display scaling never enlarges decode buffers.
    pub width: u32,
    pub height: u32,
    /// Original tkhd display dimensions as unsigned 16.16 fixed-point values.
    pub display_size_16_16: (u32, u32),
    pub track_duration: u64,
    pub timescale: u32,
    pub duration: u64,
    implicit_local: bool,
    // Legacy URI metadata packets may refer to identical immutable bytes.
    // Only set after the complete fixed-size table has been validated.
    pub(super) shared_metadata: bool,
    pub(super) trak: &'a [u8],
    pub(super) table: &'a [u8],
    references: Vec<SequenceReference>,
    entries: Vec<SequenceEntry<'a>>,
    runs: Arc<Vec<fragments::Run<'a>>>,
    pub(super) side: Vec<super::annotations::Section<'a>>,
    prefix_media: Option<usize>,
    // A zero-duration final elst entry resolved against the complete set of runs.
    pub(super) open_edit: bool,
    offsets: bool,
}

/// Decoder parameters for one visual sample description, independent of
/// any sample index or complete file. Spacing is horizontal to vertical.
#[derive(Debug)]
pub struct VisualDescription<'a> {
    pub width: u32,
    pub height: u32,
    pub pixel_aspect_ratio: (u32, u32),
    pub color: Option<crate::Nclx>,
    pub entry: super::VisualEntry<'a>,
    pub auxiliary_type: Option<&'a [u8]>,
}

impl<'a> SequenceTrack<'a> {
    /// Read one local stsd entry by its one-based packet description index.
    pub fn visual_description(&self, index: u32) -> Result<VisualDescription<'a>> {
        if self.entry(index).is_none() || !matches!(&self.handler, b"pict" | b"vide" | b"auxv") {
            return Err(Error::Invalid("visual description index"));
        }
        self.local()?;
        let mut table = full(table_required(self.table, b"stsd")?)?;
        table.take(4)?;
        let b = Boxes::new(table.0)
            .nth(index as usize - 1)
            .ok_or(Error::Missing("sample entry"))??;
        let d = super::description(b.kind, b.payload, self, false)?;
        Ok(VisualDescription {
            width: d.width,
            height: d.height,
            pixel_aspect_ratio: d.pixel_aspect_ratio,
            color: d.color,
            entry: d.entry,
            auxiliary_type: d.aux_type,
        })
    }

    pub(super) fn movie_ticks(&self, duration: u64, movie_scale: u32) -> Result<u64> {
        (u128::from(duration) * u128::from(movie_scale))
            .div_ceil(u128::from(self.timescale))
            .try_into()
            .map_err(|_| Error::Limit)
    }

    pub(super) fn forward(&self, file: &'a [u8]) -> Option<FragmentSamples<'a>> {
        FragmentSamples::new(self, file)
    }
    /// Repetition count exposed by the libheif 1.23 C API. Zero signals a
    /// fallback to the media timeline for an unrecognised edit list.
    pub fn libheif_repetitions(&self, movie_scale: u32, movie_duration: u64) -> Result<u32> {
        Ok(self
            .libheif_passes(movie_scale, movie_duration)?
            .unwrap_or(0))
    }

    /// libheif 1.23 only interprets a single, full-media repeating entry
    /// with matching clocks. Other structurally valid lists play the media
    /// once (None). A recognized repeat may have zero *complete* passes.
    /// Rates do not participate in the C API's recognition rule.
    pub fn libheif_passes(&self, movie_scale: u32, movie_duration: u64) -> Result<Option<u32>> {
        let Some(edts) = optional(self.trak, b"edts")? else {
            return Ok(Some(1));
        };
        let Some(elst) = optional(edts, b"elst")? else {
            return Ok(Some(1));
        };
        let mut r = Reader(elst);
        let (version, repeat) = r.full(1, 1)?;
        let count = r.uint(4)?;
        if count > 1024 {
            return Err(Error::Limit);
        }
        if r.0.len() != count * if version == 1 { 20 } else { 12 } {
            return Err(Error::Invalid("edit count"));
        }
        if movie_scale != self.timescale
            || count != 1
            || repeat == 0
            || super::ticks(&mut r, version)? != self.duration
            || super::ticks(&mut r, version)? != 0
        {
            return Ok(None);
        }
        if self.duration == 0 {
            return Err(Error::Invalid("zero repeat duration"));
        }
        if movie_duration == u64::MAX {
            return Ok(Some(u32::MAX));
        }
        Ok(Some(
            (movie_duration / self.duration)
                .try_into()
                .unwrap_or(u32::MAX),
        ))
    }

    pub fn references(&self) -> &[SequenceReference] {
        &self.references
    }
    /// All targets of the given FourCC, in their original order.
    pub fn targets(&self, kind: [u8; 4]) -> impl Iterator<Item = u32> + '_ {
        self.references
            .iter()
            .filter(move |r| r.kind == kind)
            .map(|r| r.target)
    }
    pub fn descriptions(&self) -> &[SequenceEntry<'a>] {
        &self.entries
    }
    /// Resolve a one-based stsc sample description index.
    pub fn entry(&self, index: u32) -> Option<SequenceEntry<'a>> {
        self.entries.get(index.checked_sub(1)? as usize).copied()
    }
    pub(super) fn primary(&self) -> bool {
        self.enabled && matches!(&self.handler, b"pict" | b"vide") && self.target(b"thmb").is_none()
    }
    pub(super) fn target(&self, kind: &[u8; 4]) -> Option<u32> {
        self.targets(*kind).next()
    }
    pub(super) fn local(&self) -> Result<()> {
        let minf = required(required(self.trak, b"mdia")?, b"minf")?;
        // Legacy single-track msf1 and uncv can omit dinf. An explicit
        // data reference cannot be bypassed. Reference index 1 and complete
        // containment in a local mdat are still checked independently.
        if (self.implicit_local
            || (self.primary()
                && !self.entries.is_empty()
                && self.entries.iter().all(|e| &e.kind == b"uncv")))
            && optional(minf, b"dinf")?.is_none()
        {
            return Ok(());
        }
        let mut refs = full(required(required(minf, b"dinf")?, b"dref")?)?;
        if refs.uint(4)? != 1 {
            return Err(Error::Unsupported("external media"));
        }
        // GoPro uses the QuickTime alias entry for local data. Require
        // precisely the self-contained flag and no alias record or path.
        let kind = if refs.0.get(4..8) == Some(b"alis") {
            b"alis"
        } else {
            b"url "
        };
        if only(refs.0, kind)? != [0, 0, 0, 1] {
            return Err(Error::Unsupported("external media"));
        }
        Ok(())
    }
}

/// The audible part of one physical packet after normal-rate audio edits.
/// PTS, offset and duration use the audio media clock. For AAC with one
/// tick per PCM sample, these are sample frames per channel, not bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AudioWindow {
    pub sample_index: usize,
    pub description_index: u32,
    pub pts: u64,
    pub offset: u32,
    pub duration: u32,
}

/// Optional bounds checked before expanding any track's sample tables.
/// Zero disables a caller limit, never the built-in structural ceilings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SequenceLimits {
    /// libheif defaults to 18,000,000. Rust also caps the physical index
    /// at one million samples per track.
    pub max_sequence_frames: u32,
    /// Aggregate reservation budget for physical sample records and
    /// chunk ranges, in bytes. This is not a process-wide allocation cap.
    pub max_index_bytes: u64,
}

impl Default for SequenceLimits {
    fn default() -> Self {
        Self {
            max_sequence_frames: 18_000_000,
            max_index_bytes: 0,
        }
    }
}

impl SequenceLimits {
    fn check(self, table: &[u8], total: &mut u64) -> Result<()> {
        let mut sizes = full(table_required(table, b"stsz")?)?;
        sizes.take(4)?;
        let count = sizes.uint(4)?;
        let exceeds = |n| self.max_sequence_frames != 0 && n > self.max_sequence_frames as usize;
        if count > super::MAX_SAMPLES || exceeds(count) {
            return Err(Error::Limit);
        }
        if let Some(sdtp) = table_optional(table, b"sdtp")? {
            let n = full(sdtp)?.0.len();
            if exceeds(n) || n > super::MAX_SAMPLES {
                return Err(Error::Limit);
            }
        }
        if self.max_index_bytes != 0 {
            let chunks = match (
                table_optional(table, b"stco")?,
                table_optional(table, b"co64")?,
            ) {
                (Some(d), None) => super::entries(d, 4)?.0.len() / 4,
                (None, Some(d)) => super::entries(d, 8)?.0.len() / 8,
                _ => return Err(Error::Invalid("chunk offset table")),
            };
            *total += count as u64 * size_of::<SequenceSample>() as u64
                + chunks as u64 * size_of::<Range<usize>>() as u64;
            if *total > self.max_index_bytes {
                return Err(Error::Limit);
            }
        }
        Ok(())
    }
}

/// Directory of a self-contained movie, including complete fragmented input. Enumeration does not
/// require an installed codec, and never decodes or fetches any media.
#[derive(Debug)]
pub struct SequenceMovie<'a> {
    pub timescale: u32,
    pub duration: u64,
    pub(super) file: &'a [u8],
    pub(super) media: Vec<Range<usize>>,
    tracks: Vec<SequenceTrack<'a>>,
}
impl<'a> SequenceMovie<'a> {
    pub fn parse(file: &'a [u8]) -> Result<Self> {
        Self::parse_with_limits(file, SequenceLimits::default())
    }

    /// Probe a still or an empty input without manufacturing a movie.
    /// Malformed boxes and invalid movies still propagate their errors.
    pub fn parse_optional(file: &'a [u8]) -> Result<Option<Self>> {
        if file.is_empty() {
            return Ok(None);
        }
        FileType::parse(file).map_err(|_| Error::Invalid("sequence ftyp"))?;
        for b in Boxes::new(file) {
            if matches!(&b?.kind, b"moov" | b"moof") {
                return Self::parse(file).map(Some);
            }
        }
        Ok(None)
    }

    /// Enforce caller-supplied limits across all tracks before sample access.
    pub fn parse_with_limits(file: &'a [u8], limits: SequenceLimits) -> Result<Self> {
        let movie = Self::directory(file, limits)?;
        movie.check_links()?;
        Ok(movie)
    }

    // Never expose a directory until the reference graph has been validated.
    pub(super) fn avif_with_legacy_alpha(file: &'a [u8]) -> Result<super::AvifTrack<'a>> {
        let movie = Self::directory(file, SequenceLimits::default())?;
        if movie
            .tracks
            .iter()
            .any(|t| &t.handler == b"pict" && t.target(b"auxl").is_some())
        {
            return super::tracks::legacy_alpha(&movie);
        }
        movie.check_links()?;
        super::tracks::select(&movie, None)
    }

    fn directory(file: &'a [u8], limits: SequenceLimits) -> Result<Self> {
        FileType::parse(file).map_err(|_| Error::Invalid("sequence ftyp"))?;
        let mut media = Vec::new();
        let mut movie = None;
        let mut fragmented = false;
        for (i, entry) in Boxes::new(file).enumerate() {
            let b = entry?;
            match &b.kind {
                b"moov" => set(&mut movie, b.payload)?,
                b"mdat" => {
                    let limit = if fragmented {
                        fragments::MAX_FRAGMENTS
                    } else {
                        1024
                    };
                    if media.len() >= limit {
                        return Err(Error::Limit);
                    }
                    media.push(b.payload_offset..b.payload_offset + b.payload.len());
                }
                b"moof" => {
                    if movie.is_none() || b.payload.is_empty() {
                        return Err(Error::Unsupported("fragmented sequence"));
                    }
                    fragmented = true;
                }
                b"ftyp" if i != 0 => return Err(Error::Invalid("duplicate ftyp")),
                _ => {}
            }
        }
        let moov = movie.ok_or(Error::Missing("moov"))?;
        let extension = optional(moov, b"mvex")?;
        if extension.is_none() && fragmented {
            return Err(Error::Unsupported("incomplete fragmented sequence"));
        }
        // FFmpeg may declare mvex and keep a short, complete movie in
        // the initial sample tables, without emitting a subsequent moof.
        // Run the fragment checks even then, including trex and duration.
        let mut movie = Self::initial(file, moov, extension.is_some(), limits)?;
        if let Some(mvex) = extension {
            movie.duration = fragments::read(
                file,
                &media,
                mvex,
                &mut movie.tracks,
                movie.timescale,
                movie.duration,
                limits,
            )?;
        }
        movie.media = media;
        if movie.tracks.iter().map(|t| t.track_duration).max() != Some(movie.duration)
            && !movie.trailing_metadata()?
        {
            return Err(Error::Invalid("movie duration"));
        }
        Ok(movie)
    }

    // Some cameras end mvhd on the longest presentation track, but retain
    // the whole sensor sample straddling that cut. Do not normalize either
    // clock or accept an extra record entirely outside the presentation.
    fn trailing_metadata(&self) -> Result<bool> {
        if self.is_fragmented()
            || !self.tracks.iter().any(|t| t.primary())
            || self
                .tracks
                .iter()
                .filter(|t| &t.handler != b"meta")
                .map(|t| t.track_duration)
                .max()
                != Some(self.duration)
        {
            return Ok(false);
        }
        for t in self
            .tracks
            .iter()
            .filter(|t| t.track_duration > self.duration)
        {
            if &t.handler != b"meta"
                || t.entries.len() != 1
                || &t.entries[0].kind != b"gpmd"
                || table_optional(t.table, b"ctts")?.is_some()
                || table_optional(t.table, b"cslg")?.is_some()
                || optional(t.trak, b"edts")?.is_some()
                || u128::from(t.duration) * u128::from(self.timescale)
                    != u128::from(t.track_duration) * u128::from(t.timescale)
            {
                return Ok(false);
            }
            let Some(last) = self.sample_iter(t.id)?.last() else {
                return Ok(false);
            };
            if last.dts.checked_add(u64::from(last.decode_duration)) != Some(t.duration)
                || u128::from(last.dts) * u128::from(self.timescale)
                    >= u128::from(self.duration) * u128::from(t.timescale)
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn initial(
        file: &'a [u8],
        moov: &'a [u8],
        fragmented: bool,
        limits: SequenceLimits,
    ) -> Result<Self> {
        let (timescale, duration) = clock(required(moov, b"mvhd")?, true, fragmented)?;
        let mut tracks = Vec::new();
        let mut total = 0;
        for b in Boxes::new(moov) {
            let b = b?;
            if &b.kind != b"trak" {
                continue;
            }
            if tracks.len() >= MAX_TRACKS {
                return Err(Error::Limit);
            }
            let t = read_track(b.payload, fragmented)?;
            if !fragmented {
                limits.check(t.table, &mut total)?;
            }
            if tracks.iter().any(|old: &SequenceTrack<'_>| old.id == t.id) {
                return Err(Error::Unsupported("duplicate sequence track ID"));
            }
            tracks.push(t);
        }
        Ok(Self {
            timescale,
            duration,
            file,
            media: Vec::new(),
            tracks,
        })
    }

    /// True when media is indexed by validated movie fragment runs.
    pub fn is_fragmented(&self) -> bool {
        self.tracks.iter().any(|t| !t.runs.is_empty())
    }

    pub fn tracks(&self) -> &[SequenceTrack<'a>] {
        &self.tracks
    }
    /// ID zero selects the first enabled main picture or video track.
    pub fn track(&self, id: u32) -> Option<&SequenceTrack<'a>> {
        self.tracks
            .iter()
            .find(|t| if id == 0 { t.primary() } else { t.id == id })
    }
    /// Select an AV1 timeline using the validated directory.
    pub fn avif_track(&self, id: u32) -> Result<super::AvifTrack<'a>> {
        super::tracks::select(self, Some(id))
    }
    /// Select a HEVC timeline using the validated directory.
    pub fn heic_track(&self, id: u32) -> Result<super::HeicTrack<'a>> {
        super::tracks::select(self, Some(id))
    }

    /// Select a VVC timeline using the validated directory.
    pub fn vvc_track(&self, id: u32) -> Result<super::VvcTrack<'a>> {
        super::tracks::select(self, Some(id))
    }

    /// Select an AVC timeline using the validated directory.
    pub fn avc_track(&self, id: u32) -> Result<super::AvcTrack<'a>> {
        super::tracks::select(self, Some(id))
    }

    /// Select an uncompressed timeline using the validated directory.
    pub fn uncompressed_track(&self, id: u32) -> Result<super::UncompressedTrack<'a>> {
        super::tracks::select(self, Some(id))
    }
    /// Select a Motion JPEG timeline.
    pub fn jpeg_track(&self, id: u32) -> Result<super::JpegTrack<'a>> {
        super::tracks::select(self, Some(id))
    }

    pub fn jpeg2000_track(&self, id: u32) -> Result<super::Jpeg2000Track<'a>> {
        super::tracks::select(self, Some(id))
    }

    /// Select a mixed visual timeline after applying this directory's limits.
    pub fn visual_track(&self, id: u32) -> Result<super::MixedTrack<'a>> {
        super::tracks::select(self, Some(id))
    }
    /// Real IDs of tracks referring to `target` with the supplied FourCC.
    pub fn referring_tracks(&self, target: u32, kind: [u8; 4]) -> impl Iterator<Item = u32> + '_ {
        self.tracks
            .iter()
            .filter(move |t| t.targets(kind).any(|id| id == target))
            .map(|t| t.id)
    }
    /// First physical sample of each chunk, numbered from zero. Each
    /// fragmented run is one chunk. This only reads the container mapping,
    /// use [Self::samples] or [Self::sample_iter] to validate packet data.
    pub fn sample_chunk_starts(&self, id: u32) -> Result<Vec<usize>> {
        let t = self.track(id).ok_or(Error::Missing("track ID"))?;
        t.local()?;
        let mut out = Vec::new();
        let mut position = if t.runs.is_empty() || t.prefix_media.is_some() {
            super::cursor::flat_starts(self.file, t.table, t.entries.len(), &mut out)?
        } else {
            0
        };
        out.try_reserve_exact(t.runs.len())
            .map_err(|_| Error::Limit)?;
        for run in t.runs.iter() {
            out.push(position);
            position += run.count;
        }
        Ok(out)
    }

    /// Read a track's physical samples. Payloads borrow the input. Media
    /// timestamps do not include edits, gaps or additional playback passes.
    pub fn samples(&self, id: u32) -> Result<Vec<SequenceSample<'a>>> {
        self.samples_with_limit(id, 0)
    }

    /// Bound the size of any single raw sample in bytes. Zero keeps the
    /// internal ceiling. The encoded bytes themselves remain borrowed.
    pub fn samples_with_limit(&self, id: u32, max_bytes: usize) -> Result<Vec<SequenceSample<'a>>> {
        let t = self.track(id).ok_or(Error::Missing("track ID"))?;
        t.local()?;
        self.sample_index(t, max_bytes, false)
            .map(|(samples, _)| samples)
    }

    pub(super) fn sample_index(
        &self,
        t: &SequenceTrack<'a>,
        max_bytes: usize,
        keep: bool,
    ) -> Result<(Vec<SequenceSample<'a>>, super::composition::Composition)> {
        let media = &self.media[..t.prefix_media.unwrap_or(self.media.len())];
        if !t.runs.is_empty() {
            return fragments::index(self.file, media, t, max_bytes, keep);
        }
        let mut samples = if t.shared_metadata {
            let packets = self.sample_iter(t.id)?;
            let mut samples = Vec::new();
            samples
                .try_reserve_exact(packets.len())
                .map_err(|_| Error::Limit)?;
            samples.extend(packets);
            samples
        } else {
            index(self.file, media, t.table, t.entries.len())?
        };
        if max_bytes != 0 && samples.iter().any(|s| s.bytes.len() > max_bytes) {
            return Err(Error::Limit);
        }
        let composition =
            super::composition::parse(t.table, &t.entries, &mut samples, t.duration, keep)?;
        Ok((samples, composition))
    }

    /// Return sample-accurate presentation intervals, skipping gaps and
    /// encoder delay. The first window may require decoding earlier packets.
    /// Use with full untrimmed decoder output, never apply the offsets twice.
    /// Reject non-integral media positions instead of rounding per packet.
    pub fn audio_windows(&self, id: u32) -> Result<Vec<AudioWindow>> {
        let (mut edits, clock) = self.audio_program(id)?;
        let t = self.track(id).ok_or(Error::Missing("audio track"))?;
        let samples = self.samples(id)?;
        if edits.is_empty() {
            edits.push(super::SequenceEdit {
                duration: t.duration,
                media_time: Some(0),
                rate: 65536,
            });
        } else {
            for e in &mut edits {
                e.duration = super::write::rescale(e.duration, clock, t.timescale)?;
            }
        }
        let mut result = Vec::new();
        let mut pts = 0u64;
        for edit in edits {
            let next = pts.checked_add(edit.duration).ok_or(Error::Limit)?;
            if let Some(start) = edit.media_time {
                let end = start.checked_add(edit.duration).ok_or(Error::Limit)?;
                let first =
                    samples.partition_point(|s| s.dts + u64::from(s.decode_duration) <= start);
                for (i, s) in samples
                    .iter()
                    .enumerate()
                    .skip(first)
                    .take_while(|(_, s)| s.dts < end)
                {
                    if result.len() >= super::MAX_SAMPLES {
                        return Err(Error::Limit);
                    }
                    let lo = start.max(s.dts);
                    let hi = end.min(s.dts + u64::from(s.decode_duration));
                    result.push(AudioWindow {
                        sample_index: i,
                        description_index: s.description_index,
                        pts: pts + (lo - start),
                        offset: (lo - s.dts) as u32,
                        duration: (hi - lo) as u32,
                    });
                }
            }
            pts = next;
        }
        Ok(result)
    }

    /// Resolve the project-defined, fixed calibration of a depth track by
    /// its auxiliary ID. Refuse to silently discard updates or extrinsics.
    pub fn depth_calibration(&self, depth_id: u32) -> Result<Option<crate::DepthCalibration>> {
        let Some(mut timeline) = self.depth_calibration_timeline(depth_id)? else {
            return Ok(None);
        };
        if !timeline.fixed {
            return Err(Error::Unsupported("use depth_calibration_timeline"));
        }
        Ok(timeline.samples.pop().map(|s| s.calibration))
    }

    /// Resolve either a v1 static sample or v2 timed snapshots for this
    /// depth ID. One unedited metadata track must cover exactly its target.
    pub fn depth_calibration_timeline(
        &self,
        depth_id: u32,
    ) -> Result<Option<super::DepthCalibrationTimeline>> {
        use super::{
            DepthCalibrationSample, DepthCalibrationTimeline, TIMED_DEPTH_CALIBRATION_URI,
        };
        let t = self.track(depth_id).ok_or(Error::Missing("track ID"))?;
        let track = super::tracks::select::<super::VisualEntry<'_>>(self, Some(depth_id))?;
        if !matches!(track.kind, super::SequenceTrackKind::Depth { .. }) {
            return Err(Error::Invalid("not a depth track"));
        }
        let mut value = None;
        for meta in self.tracks.iter().filter(|s| {
            s.targets(*b"cdsc").any(|id| id == depth_id)
                && s.entries.iter().any(|e| {
                    matches!(
                        e.uri,
                        Some(crate::DEPTH_CALIBRATION_URI | TIMED_DEPTH_CALIBRATION_URI)
                    )
                })
        }) {
            if value.is_some()
                || !meta.enabled
                || &meta.handler != b"meta"
                || meta.entries.len() != 1
                || meta.targets(*b"cdsc").count() != 1
                || meta.track_duration != t.track_duration
                || u128::from(meta.duration) * u128::from(self.timescale)
                    != u128::from(t.track_duration) * u128::from(meta.timescale)
                || optional(meta.trak, b"edts")?.is_some()
                || table_optional(meta.table, b"ctts")?.is_some()
            {
                return Err(Error::Invalid("depth calibration track"));
            }
            let samples = self.samples(meta.id)?;
            let fixed = meta.entries[0].uri == Some(crate::DEPTH_CALIBRATION_URI);
            if samples.is_empty() || (fixed && samples.len() != 1) {
                return Err(Error::Invalid("depth sample count"));
            }
            let mut timeline = DepthCalibrationTimeline {
                id: depth_id,
                scale: meta.timescale,
                fixed,
                ends: Vec::new(),
                samples: Vec::new(),
            };
            timeline
                .ends
                .try_reserve_exact(samples.len())
                .map_err(|_| Error::Limit)?;
            timeline
                .samples
                .try_reserve_exact(samples.len())
                .map_err(|_| Error::Limit)?;
            let mut budget = super::MAX_PACKET;
            for s in samples {
                budget = budget.checked_sub(s.bytes.len()).ok_or(Error::Limit)?;
                let sample = if fixed {
                    DepthCalibrationSample {
                        calibration: crate::DepthCalibration::from_sample(s.bytes)?,
                        duration: s.duration,
                        extrinsics: None,
                    }
                } else {
                    DepthCalibrationSample::from_sample(s.bytes, s.duration)?
                };
                timeline.ends.push(s.dts + u64::from(s.duration));
                timeline.samples.push(sample);
            }
            value = Some(timeline);
        }
        Ok(value)
    }

    fn check_links(&self) -> Result<()> {
        for t in &self.tracks {
            let visual = matches!(&t.handler, b"pict" | b"vide");
            if (&t.handler == b"auxv") != t.target(b"auxl").is_some() {
                return Err(Error::Invalid("auxiliary track reference"));
            }
            for r in &t.references {
                let dest = self
                    .track(r.target)
                    .ok_or(Error::Invalid("dangling track reference"))?;
                let valid = match &r.kind {
                    b"prem" => {
                        visual && &dest.handler == b"auxv" && dest.target(b"auxl") == Some(t.id)
                    }
                    b"auxl" => matches!(&dest.handler, b"pict" | b"vide"),
                    b"thmb" => visual && dest.primary(),
                    _ => true,
                };
                if !valid
                    || (matches!(&r.kind, b"auxl" | b"prem" | b"thmb") && t.enabled != dest.enabled)
                {
                    return Err(Error::Invalid("track reference role"));
                }
            }
        }
        Ok(())
    }
}

fn visual(e: &SequenceEntry<'_>) -> bool {
    matches!(
        &e.kind,
        b"av01"
            | b"hvc1"
            | b"hev1"
            | b"vvc1"
            | b"vvi1"
            | b"avc1"
            | b"avc3"
            | b"jpeg"
            | b"mjpg"
            | b"j2ki"
            | b"uncv"
            | b"mski"
    )
}

fn read_track(trak: &[u8], fragmented: bool) -> Result<SequenceTrack<'_>> {
    let h = header(required(trak, b"tkhd")?, fragmented)?;
    read_track_with_header(trak, fragmented, h, false)
}

fn read_track_with_header(
    trak: &[u8],
    fragmented: bool,
    h: super::tracks::Header,
    implicit_local: bool,
) -> Result<SequenceTrack<'_>> {
    let mdia = required(trak, b"mdia")?;
    let mut handler = full(required(mdia, b"hdlr")?)?;
    handler.take(4)?;
    let code = handler.fourcc()?;
    handler.take(12)?;
    let handler = code;
    let (timescale, duration) = clock(required(mdia, b"mdhd")?, false, fragmented)?;
    let table = required(required(mdia, b"minf")?, b"stbl")?;
    let mut stsd = full(table_required(table, b"stsd")?)?;
    let count = stsd.uint(4)?;
    if !(1..=256).contains(&count) {
        return Err(Error::Limit);
    }
    let mut entries = Vec::with_capacity(count);
    let mut dimensions = (h.width >> 16, h.height >> 16);
    let mut pixels = (0, 0);
    let is_visual = matches!(&handler, b"vide" | b"pict" | b"auxv");
    for b in Boxes::new(stsd.0) {
        let b = b?;
        if entries.len() >= count {
            return Err(Error::Invalid("sample description count"));
        }
        let mut data = Reader(b.payload);
        data.take(6)?;
        if data.uint(2)? != 1 {
            return Err(Error::Invalid("data reference index"));
        }
        // The width/height fields of a VisualSampleEntry are integral
        // pixels. tkhd describes the presentation after aspect correction.
        if is_visual
            && b.payload.len() >= 78
            && visual(&SequenceEntry {
                kind: b.kind,
                uri: None,
            })
        {
            let mut raw = Reader(&b.payload[24..]);
            pixels.0 = pixels.0.max(raw.uint(2)? as u32);
            pixels.1 = pixels.1.max(raw.uint(2)? as u32);
        }
        let uri = if &b.kind == b"urim" {
            if &handler != b"meta" {
                return Err(Error::Invalid("metadata handler"));
            }
            // A missing optional URI is exposed as an error at the C query.
            // Any supplied payload still goes through the regular validation.
            if implicit_local && data.0.is_empty() {
                entries.push(SequenceEntry {
                    kind: b.kind,
                    uri: None,
                });
                continue;
            }
            let bytes = full(required(data.0, b"uri ")?)?.0;
            let bytes = bytes
                .strip_suffix(&[0])
                .filter(|s| !s.is_empty() && !s.contains(&0))
                .ok_or(Error::Invalid("metadata URI"))?;
            Some(std::str::from_utf8(bytes).map_err(|_| Error::Invalid("metadata URI"))?)
        } else {
            None
        };
        entries.push(SequenceEntry { kind: b.kind, uri });
    }
    if entries.len() != count {
        return Err(Error::Invalid("sample description count"));
    }
    // Unknown entries may be present but a visual chunk cannot select one
    // without a visual decoder. Do not reject dormant descriptions.
    if matches!(&handler, b"pict" | b"vide" | b"auxv") && !entries.iter().all(visual) {
        let mut runs = super::entries(table_required(table, b"stsc")?, 12)?;
        while !runs.0.is_empty() {
            let first = runs.uint(4)?;
            runs.take(4)?;
            let n = runs.uint(4)?;
            if !runs.0.is_empty() && Reader(runs.0).uint(4)? == first {
                continue;
            }
            if n == 0 || !entries.get(n - 1).is_some_and(visual) {
                return Err(if implicit_local {
                    Error::Invalid("nonvisual sample description")
                } else {
                    Error::Unsupported("nonvisual sample description")
                });
            }
        }
    }
    let mut references = Vec::new();
    if let Some(tref) = optional(trak, b"tref")? {
        for b in Boxes::new(tref) {
            let b = b?;
            if b.payload.is_empty()
                || b.payload.len() % 4 != 0
                || references
                    .iter()
                    .any(|r: &SequenceReference| r.kind == b.kind)
                || (matches!(&b.kind, b"prem" | b"auxl" | b"thmb") && b.payload.len() != 4)
            {
                return Err(Error::Invalid("track reference list"));
            }
            let mut ids = Reader(b.payload);
            while !ids.0.is_empty() {
                if references.len() >= MAX_REFS {
                    return Err(Error::Limit);
                }
                let target = ids.uint(4)? as u32;
                let edge = SequenceReference {
                    kind: b.kind,
                    target,
                };
                if target == 0 || target == h.id {
                    return Err(Error::Invalid("track reference target"));
                }
                references.push(edge);
            }
        }
    }
    // Legacy writers can omit both presentation dimensions, leaving the
    // sample descriptions as the only source of the coded canvas.
    if is_visual
        && pixels.0 != 0
        && pixels.1 != 0
        && ((h.width != 0 && h.height != 0) || (implicit_local && h.width == 0 && h.height == 0))
    {
        dimensions = pixels;
    }
    Ok(SequenceTrack {
        id: h.id,
        handler,
        enabled: h.enabled,
        width: dimensions.0,
        height: dimensions.1,
        display_size_16_16: (h.width, h.height),
        track_duration: h.length,
        implicit_local,
        shared_metadata: false,
        timescale,
        duration,
        trak,
        table,
        references,
        entries,
        runs: Arc::default(),
        side: Vec::new(),
        prefix_media: None,
        open_edit: false,
        offsets: false,
    })
}
