// SPDX-License-Identifier: LGPL-3.0-or-later
//! Non-fragmented AVIF and HEIC timelines. Only opt-in legacy Alpha binding needs the still-image meta box.
use crate::boxes::{ItemError as Error, Reader, Result};
use crate::{Boxes, FileType, Nclx};
use std::ops::Range;

mod annotations;
pub use annotations::{AuxiliaryOptions, AuxiliaryStream, SampleMetadata, TrackMetadata};
mod calibration;
pub use calibration::{
    DepthCalibrationSample, DepthCalibrationTimeline, TIMED_DEPTH_CALIBRATION_URI,
};
mod composition;
mod edits;
mod export;
pub use export::{PlayerExport, PlayerExportOptions};
mod vvc;
pub use vvc::VvcTrack;
mod avc;
pub use avc::AvcTrack;
mod hevc;
mod mixed;
mod work;
pub use work::{SequenceCodec, SequenceDecodeBudget};
mod movie;
pub use mixed::{
    DecoderRun, Jpeg2000Entry, Jpeg2000Track, JpegEntry, JpegTrack, MixedTrack, UncompressedEntry,
    UncompressedTrack, VisualEntry,
};
mod packets;
mod tracks;
mod write;
pub use edits::{SequenceEdit, SequenceFrameTiming};
pub use hevc::{HeicTrack, HevcEntry};
pub use movie::{
    AudioWindow, SequenceEntry, SequenceLimits, SequenceMovie, SequenceReference, SequenceTrack,
};
pub use tracks::{SequencePlays, SequenceTrackKind};
pub use write::{
    CttsVersion, MetadataSample, SequenceConfig, SequenceDescriptions, SequenceEditList,
    SequenceMuxer, SequenceWriter, VisualHandler,
};

/// Playback settings for the compatibility constructors. Track zero
/// selects the first main picture. Thread zero selects the plugin default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SequenceDecodingOptions {
    pub track_id: u32,
    pub num_codec_threads: u32,
    pub ignore_sequence_editlist: bool,
    /// Bound repetitions (including the first pass) even for infinite loops.
    pub max_plays: u32,
    pub limits: SequenceLimits,
}
impl Default for SequenceDecodingOptions {
    fn default() -> Self {
        Self {
            track_id: 0,
            num_codec_threads: 0,
            ignore_sequence_editlist: false,
            max_plays: 1,
            limits: Default::default(),
        }
    }
}

const MAX_SAMPLES: usize = 1_000_000;
const MAX_PACKET: usize = 256 << 20;

/// One unmodified container sample in decode order. Times are integer
/// media ticks. The sync flag is the container's declaration. A tiled frame
/// can span two samples. See [AvifTrack::decoder_input] for AV1 packetization.
#[derive(Clone, Copy, Debug)]
pub struct SequenceSample<'a> {
    pub bytes: &'a [u8],
    /// Decode timestamp and sample delta from stts, before edits.
    pub dts: u64,
    pub decode_duration: u32,
    /// Display time relative to the first visible composition time. For
    /// a decode-only sample both this field and duration are zero.
    pub pts: u64,
    pub duration: u32,
    pub is_sync: bool,
    /// One-based stsd entry selected by this sample’s chunk.
    pub description_index: u32,
}

/// Validated AV1 sample description of an AVIF animation.
#[derive(Debug)]
pub struct Av1Entry<'a> {
    pub av1_config: &'a [u8],
}

/// One enabled, self-contained AV1 visual track.
pub type AvifTrack<'a> = VisualTrack<'a, Av1Entry<'a>>;

/// Visual timeline. Direct configuration and color fields refer to the first sample.
/// Movie and track clocks are distinct. Use `timescale` for media timestamps.
#[derive(Debug)]
pub struct VisualTrack<'a, Entry> {
    pub id: u32,
    pub kind: SequenceTrackKind,
    /// Media handler (pict, vide or auxv).
    pub handler: [u8; 4],
    /// Number of passes, including a possible partial final pass.
    pub plays: SequencePlays,
    /// Presentation length in movie ticks, including repetitions.
    /// Indefinite lengths use u64::MAX.
    pub track_duration: u64,
    pub width: u32,
    pub height: u32,
    pub movie_timescale: u32,
    /// Movie ticks, with u64::MAX for the indefinite-duration sentinel.
    pub movie_duration: u64,
    /// Media ticks per second.
    pub timescale: u32,
    /// Physical media duration before any edits, in media ticks.
    pub duration: u64,
    descriptions: Vec<Description<'a, Entry>>,
    switches: Vec<usize>,
    pub color: Option<Nclx>,
    presentation: edits::Presentation,
    composition: composition::Composition,
    samples: Vec<SequenceSample<'a>>,
    alpha: Option<Box<Self>>,
    depth: Option<Box<Self>>,
    premultiplied: bool,
    thumbnail: Option<Box<Self>>,
    audio_ids: Vec<u32>,
    // Resolve sibling audio and depth metadata lazily only when exporting.
    source_file: &'a [u8],
}

// Preserve direct read access to track.av1_config and expose only
// configuration fields that actually belong to this track's codec.
impl<Entry> std::ops::Deref for VisualTrack<'_, Entry> {
    type Target = Entry;
    fn deref(&self) -> &Entry {
        &self.descriptions[self.samples[0].description_index as usize - 1].entry
    }
}

trait SampleEntry<'a>: Sized {
    fn parse_entry(kind: [u8; 4], boxes: &'a [u8]) -> Result<Self>;
    fn monochrome(&self) -> bool;
    fn av1_420(&self) -> bool {
        false
    }
    fn check_dimensions(&self, _size: (u32, u32)) -> Result<()> {
        Ok(())
    }
    fn index_dependencies(&mut self, _table: &[u8], _count: usize) {}
}

impl<'a> SampleEntry<'a> for Av1Entry<'a> {
    fn parse_entry(kind: [u8; 4], boxes: &'a [u8]) -> Result<Self> {
        if &kind != b"av01" {
            return Err(Error::Unsupported("sample description type"));
        }
        let config = required(boxes, b"av1C")?;
        if config.len() < 4 || config[0] != 0x81 || config.len() > MAX_PACKET {
            return Err(Error::Invalid("track av1C"));
        }
        config_obus(&config[4..])?;
        Ok(Self { av1_config: config })
    }

    fn monochrome(&self) -> bool {
        self.av1_config[2] & 0x10 != 0
    }

    fn av1_420(&self) -> bool {
        let flags = self.av1_config[2];
        // Main profile for 8/10 bits, Professional for 12. Reject the
        // reserved chroma position even for an unused description.
        flags & 3 != 3
            && matches!(
                (self.av1_config[1] >> 5, flags & 0x7c),
                (0, 0x0c | 0x4c) | (2, 0x6c)
            )
    }
}

impl<'a> AvifTrack<'a> {
    /// Select the unique enabled `pict` or `vide` track independently of the still
    /// primary. Bind synchronized alpha and depth tracks by `auxl` and
    /// `auxi`. Audio is identified but not read. Each visual track needs
    /// same-size `av01` descriptions with independent switch points.
    pub fn parse(file: &'a [u8]) -> Result<Self> {
        Self::check_brand(file)?;
        tracks::select(&SequenceMovie::parse(file)?, None)
    }

    /// Like [Self::parse], also accepting an old two-`pict` AVIF layout.
    /// The untyped `auxl` track must share its first sample with an explicitly
    /// typed Alpha item. The main track must likewise share the primary item.
    /// A monochrome track or an unrelated transparent cover is insufficient.
    pub fn parse_with_legacy_alpha(file: &'a [u8]) -> Result<Self> {
        Self::check_brand(file)?;
        SequenceMovie::avif_with_legacy_alpha(file)
    }

    fn check_brand(file: &[u8]) -> Result<()> {
        let ftyp = FileType::parse(file).map_err(|_| Error::Invalid("sequence ftyp"))?;
        if &ftyp.major_brand != b"avis" && !ftyp.compatible_brands().any(|b| &b == b"avis") {
            return Err(Error::Unsupported("AVIF sequence brand"));
        }
        Ok(())
    }

    /// Select a track by its ID. Zero selects the first main visual track.
    /// Also accepts non-fragmented MP4 with self-contained av01 samples.
    pub fn parse_track(file: &'a [u8], id: u32) -> Result<Self> {
        tracks::select(&SequenceMovie::parse(file)?, Some(id))
    }
}

impl<'a, E> VisualTrack<'a, E> {
    /// Number of sample descriptions in this track.
    pub fn description_count(&self) -> usize {
        self.descriptions.len()
    }

    /// Decoder configuration for a physical sample.
    pub fn sample_entry(&self, index: usize) -> Option<&E> {
        Some(&self.descriptions[self.samples.get(index)?.description_index as usize - 1].entry)
    }

    /// Native dimensions of a physical sample. The track header describes
    /// the containing canvas, which can be larger than this sample.
    pub fn sample_dimensions(&self, index: usize) -> Option<(u32, u32)> {
        let d = &self.descriptions[self.samples.get(index)?.description_index as usize - 1];
        Some((d.width, d.height))
    }

    /// Whether this track has its own composition map.
    pub fn has_composition_offsets(&self) -> bool {
        self.composition.reordered()
    }

    /// Color signalling for a physical sample.
    pub fn sample_color(&self, index: usize) -> Option<Nclx> {
        self.descriptions[self.samples.get(index)?.description_index as usize - 1].color
    }

    /// Maximal contiguous range sharing the sample's description.
    pub fn description_range(&self, index: usize) -> Option<Range<usize>> {
        self.samples.get(index)?;
        let i = self.switches.partition_point(|&s| s <= index);
        Some(
            self.switches[..i].last().copied().unwrap_or(0)
                ..self.switches.get(i).copied().unwrap_or(self.samples.len()),
        )
    }

    /// An aligned thumbnail linked by thmb, if present.
    pub fn thumbnail_track(&self) -> Option<&Self> {
        self.thumbnail.as_deref()
    }

    /// The coverage track, if present. Explicit AV1 Alpha tracks may
    /// carry coverage in the Y plane of a 4:2:0 signal.
    pub fn alpha_track(&self) -> Option<&Self> {
        self.alpha.as_deref()
    }

    /// True for color samples associated with their Alpha by a validated `prem` reference.
    /// Decoders return the stored samples without unpremultiplication.
    pub fn is_premultiplied(&self) -> bool {
        self.premultiplied
    }

    /// The independent depth track. Its samples are not opacity values.
    pub fn depth_track(&self) -> Option<&Self> {
        self.depth.as_deref()
    }

    /// Coexisting audio tracks. No audio payloads are resolved.
    pub fn audio_track_ids(&self) -> &[u32] {
        &self.audio_ids
    }

    /// Zero-based sample containing a media tick in one pass. Intervals
    /// include their start and exclude their end, including the final end.
    pub fn sample_at_pts(&self, pts: u64) -> Option<usize> {
        if pts >= self.duration {
            return None;
        }
        let rank = self.composition.partition(&self.samples, |s| s.pts <= pts);
        Some(
            self.composition
                .physical(self.composition.slot(rank.checked_sub(1)?)),
        )
    }

    /// Original media composition time (DTS + ctts), before normalization
    /// and edits. A decode-only sample has no composition time.
    pub fn composition_time(&self, index: usize) -> Option<i64> {
        let s = self.samples.get(index)?;
        (s.duration != 0).then(|| self.composition.origin + s.pts as i64)
    }

    /// Map a physical sample to its position in decoder output order,
    /// including decode-only slots. Independent of the edit list.
    pub fn output_index(&self, sample: usize) -> Option<usize> {
        self.samples.get(sample)?;
        Some(self.composition.rank(sample))
    }

    /// Visible frame index within the current description run, before edits.
    /// Decode-only samples do not have a frame index.
    pub fn run_frame_index(&self, sample: usize) -> Option<usize> {
        let range = self.description_range(sample)?;
        if self.samples[sample].duration == 0 {
            return None;
        }
        Some(
            self.composition
                .display_index(self.composition.rank(sample))
                - self.composition.display_index(range.start),
        )
    }

    /// Inverse of [Self::output_index]. Each track can have its own permutation.
    pub fn sample_in_output_order(&self, index: usize) -> Option<usize> {
        self.samples.get(index)?;
        Some(self.composition.physical(index))
    }

    // AVC and VVC require a complete random-access picture. A false sync
    // flag can be bypassed. Only candidates inside this description and
    // outside an existing reorder group may start a new decoder.
    fn checked_restart(
        &self,
        index: usize,
        is_sync: impl Fn(&E, &[u8]) -> Result<bool>,
        allow_initial_leading: bool,
        missing: &'static str,
    ) -> Result<usize> {
        let range = self
            .description_range(index)
            .ok_or(Error::Invalid("sample index"))?;
        let entry = self
            .sample_entry(index)
            .ok_or(Error::Invalid("sample entry"))?;
        for i in (range.start..=index).rev() {
            let s = &self.samples[i];
            if s.is_sync
                // An initial IRAP may be followed in decode order by RADL
                // pictures that are displayed before it, in this same run.
                && (self.composition.rank(i) == i || (allow_initial_leading && i == range.start))
                && (i == 0 || self.composition.input_end(i - 1) == i)
                && is_sync(entry, s.bytes)?
            {
                return Ok(i);
            }
        }
        Err(Error::Invalid(missing))
    }

    /// Last common declared sync point in output order, up to and including
    /// physical sample `index`. Both argument and result address this track's
    /// physical samples. A declaration alone does not guarantee a safe restart.
    pub fn nearest_sync_sample(&self, index: usize) -> Option<usize> {
        let rank = self.output_index(index)?;
        (0..=rank).rev().find_map(|i| {
            [Some(self), self.alpha_track(), self.depth_track()]
                .into_iter()
                .flatten()
                .all(|t| t.samples[t.composition.physical(i)].is_sync)
                .then(|| self.composition.physical(i))
        })
    }

    /// Borrow the validated index. Compressed sample data stays in the file.
    pub fn samples(&self) -> &[SequenceSample<'a>] {
        &self.samples
    }
}

fn set<'a>(slot: &mut Option<&'a [u8]>, data: &'a [u8]) -> Result<()> {
    if slot.replace(data).is_some() {
        return Err(Error::Invalid("duplicate sequence box"));
    }
    Ok(())
}

// Fixed-depth lookups. Unknown informational boxes are skipped, but do
// not silently ignore anything that changes sample selection or display.
fn optional<'a>(data: &'a [u8], kind: &[u8; 4]) -> Result<Option<&'a [u8]>> {
    lookup(data, kind, false)
}

fn table_optional<'a>(data: &'a [u8], kind: &[u8; 4]) -> Result<Option<&'a [u8]>> {
    lookup(data, kind, true)
}

fn table_required<'a>(data: &'a [u8], kind: &[u8; 4]) -> Result<&'a [u8]> {
    table_optional(data, kind)?.ok_or(Error::Missing("sample table box"))
}

fn lookup<'a>(data: &'a [u8], kind: &[u8; 4], table: bool) -> Result<Option<&'a [u8]>> {
    let mut found = None;
    for entry in Boxes::new(data) {
        let b = entry?;
        match &b.kind {
            b"ctts" | b"cslg" if !table => {
                return Err(Error::Unsupported("misplaced composition box"));
            }
            b"mvex" | b"stz2" | b"sinf" | b"senc" | b"clap" | b"irot" | b"imir" => {
                return Err(Error::Unsupported("sequence transformation or dependency"));
            }
            k if k == kind => set(&mut found, b.payload)?,
            _ => {}
        }
    }
    Ok(found)
}

fn required<'a>(data: &'a [u8], kind: &[u8; 4]) -> Result<&'a [u8]> {
    optional(data, kind)?.ok_or(Error::Missing("sequence box"))
}

fn only<'a>(data: &'a [u8], kind: &[u8; 4]) -> Result<&'a [u8]> {
    let mut boxes = Boxes::new(data);
    let entry = boxes.next().ok_or(Error::Missing("sequence entry"))??;
    if &entry.kind != kind || boxes.next().is_some() {
        return Err(Error::Unsupported("sequence entry"));
    }
    Ok(entry.payload)
}

fn full(data: &[u8]) -> Result<Reader<'_>> {
    let mut r = Reader(data);
    r.full(0, 0)?;
    Ok(r)
}

fn ticks(r: &mut Reader<'_>, version: u8) -> Result<u64> {
    Ok(if version == 1 {
        u64::from_be_bytes(r.take(8)?.try_into().unwrap())
    } else {
        r.uint(4)? as u64
    })
}

fn identity(r: &mut Reader<'_>) -> Result<()> {
    for expected in [65536, 0, 0, 0, 65536, 0, 0, 0, 1 << 30] {
        if r.uint(4)? != expected {
            return Err(Error::Unsupported("sequence matrix"));
        }
    }
    Ok(())
}

fn clock(data: &[u8], movie: bool) -> Result<(u32, u64)> {
    let mut r = Reader(data);
    let (version, _) = r.full(1, 0)?;
    r.take(if version == 1 { 16 } else { 8 })?;
    let scale = r.uint(4)? as u32;
    let duration = tracks::length(&mut r, version)?;
    if scale == 0 || duration == 0 {
        return Err(Error::Invalid("sequence clock"));
    }
    if movie {
        if r.uint(4)? != 65536 {
            return Err(Error::Unsupported("movie rate"));
        }
        r.take(12)?;
        identity(&mut r)?;
        r.take(28)?;
    } else {
        r.take(4)?;
    }
    r.end()?;
    Ok((scale, duration))
}

#[derive(Debug)]
struct Description<'a, E> {
    width: u32,
    height: u32,
    entry: E,
    color: Option<Nclx>,
    aux_type: Option<&'a [u8]>,
}

fn descriptions<'a, E: SampleEntry<'a>>(
    data: &'a [u8],
    width: u32,
    height: u32,
) -> Result<Vec<Description<'a, E>>> {
    let mut r = full(data)?;
    let count = r.uint(4)?;
    if count == 0 || count > 256 {
        return Err(Error::Limit);
    }
    let mut result = Vec::with_capacity(count);
    for b in Boxes::new(r.0) {
        let b = b?;
        if result.len() >= count {
            return Err(Error::Unsupported("sample description type"));
        }
        result.push(description::<E>(
            b.kind,
            b.payload,
            (width, height),
            count > 1,
        )?);
    }
    if result.len() != count {
        return Err(Error::Invalid("sample description count"));
    }
    Ok(result)
}

fn description<'a, E: SampleEntry<'a>>(
    kind: [u8; 4],
    data: &'a [u8],
    canvas: (u32, u32),
    dynamic: bool,
) -> Result<Description<'a, E>> {
    let mut entry = Reader(data);
    entry.take(6)?;
    if entry.uint(2)? != 1 {
        return Err(Error::Invalid("data reference index"));
    }
    entry.take(16)?;
    let (width, height) = (entry.uint(2)? as u32, entry.uint(2)? as u32);
    if width == 0
        || height == 0
        || width > canvas.0
        || height > canvas.1
        || (!dynamic && (width, height) != canvas)
    {
        return Err(Error::Unsupported("scaled sequence"));
    }
    entry.take(12)?;
    if entry.uint(2)? != 1 {
        return Err(Error::Unsupported("frames per visual sample"));
    }
    entry.take(36)?;
    let description = E::parse_entry(kind, entry.0)?;
    description.check_dimensions((width, height))?;
    if let Some(pasp) = optional(entry.0, b"pasp")? {
        let mut r = Reader(pasp);
        let x = r.uint(4)?;
        if x == 0 || r.uint(4)? != x {
            return Err(Error::Unsupported("non-square pixels"));
        }
        r.end()?;
    }
    let color = if let Some(colr) = optional(entry.0, b"colr")? {
        let mut r = Reader(colr);
        if &r.fourcc()? != b"nclx" {
            return Err(Error::Unsupported("track color profile"));
        }
        let color = Nclx {
            primaries: r.uint(2)? as u16,
            transfer: r.uint(2)? as u16,
            matrix: r.uint(2)? as u16,
            full_range: r.uint(1)? & 128 != 0,
        };
        r.end()?;
        Some(color)
    } else {
        None
    };
    let aux_type = optional(entry.0, b"auxi")?
        .map(full)
        .transpose()?
        .map(|r| r.0);
    Ok(Description {
        width,
        height,
        entry: description,
        color,
        aux_type,
    })
}

// Config OBUs precede the first sample. Never let an embedded picture in
// av1C stand in for a missing display frame. Sizes use AV1 leb128.
fn config_obus(bytes: &[u8]) -> Result<()> {
    let mut r = Reader(bytes);
    let mut sequence = false;
    while !r.0.is_empty() {
        match packets::obu(&mut r)?.0 {
            1 if !sequence => sequence = true,
            5 | 15 => {} // Metadata and padding
            _ => return Err(Error::Unsupported("track config OBU")),
        }
    }
    Ok(())
}

fn entries(data: &[u8], size: usize) -> Result<Reader<'_>> {
    let mut r = full(data)?;
    let count = r.uint(4)?;
    if count.checked_mul(size) != Some(r.0.len()) {
        return Err(Error::Invalid("sample table size"));
    }
    Ok(r)
}

fn index<'a>(
    file: &'a [u8],
    media: &[Range<usize>],
    table: &[u8],
    descriptions: usize,
) -> Result<Vec<SequenceSample<'a>>> {
    index_with_chunks(file, media, table, descriptions, |_| {})
}

fn index_with_chunks<'a>(
    file: &'a [u8],
    media: &[Range<usize>],
    table: &[u8],
    descriptions: usize,
    mut chunk: impl FnMut(usize),
) -> Result<Vec<SequenceSample<'a>>> {
    let mut sizes = full(table_required(table, b"stsz")?)?;
    let fixed = sizes.uint(4)?;
    let count = sizes.uint(4)?;
    if count > MAX_SAMPLES || count > file.len() {
        return Err(Error::Limit);
    }
    if count == 0 || sizes.0.len() != if fixed == 0 { count * 4 } else { 0 } {
        return Err(Error::Invalid("sample sizes"));
    }
    let (offsets, size) = match (
        table_optional(table, b"stco")?,
        table_optional(table, b"co64")?,
    ) {
        (Some(data), None) => (data, 4),
        (None, Some(data)) => (data, 8),
        _ => return Err(Error::Invalid("chunk offset table")),
    };
    let mut offsets = entries(offsets, size)?;
    let chunks = offsets.0.len() / size;
    let mut runs = entries(table_required(table, b"stsc")?, 12)?;
    if chunks == 0 || chunks > count || runs.uint(4)? != 1 {
        return Err(Error::Invalid("first chunk"));
    }
    let sync = table_optional(table, b"stss")?;
    let mut samples = Vec::new();
    samples.try_reserve_exact(count).map_err(|_| Error::Limit)?;
    let mut first = 1;
    let mut previous_end = 0;
    let mut out_of_order = false;
    while first <= chunks {
        let per_chunk = runs.uint(4)?;
        let description = runs.uint(4)?;
        let next = if runs.0.is_empty() {
            chunks + 1
        } else {
            runs.uint(4)?
        };
        // libheif uses upper_bound(first_chunk). Ties therefore describe
        // an empty run, with the last entry effective for that chunk.
        if next == first {
            continue;
        }
        if !(1..=descriptions).contains(&description)
            || per_chunk == 0
            || next < first
            || next > chunks + 1
            || per_chunk > (count - samples.len()) / (next - first)
        {
            return Err(Error::Invalid("sample to chunk mapping"));
        }
        for _ in first..next {
            chunk(samples.len());
            let mut start = offsets.uint(size)?;
            out_of_order |= start < previous_end;
            let pos = media.partition_point(|m| m.end <= start);
            let mdat = media
                .get(pos)
                .filter(|m| m.contains(&start))
                .ok_or(Error::Invalid("chunk outside mdat"))?;
            for _ in 0..per_chunk {
                let len = if fixed == 0 { sizes.uint(4)? } else { fixed };
                if len > MAX_PACKET {
                    return Err(Error::Limit);
                }
                if len == 0 || len > mdat.end - start {
                    return Err(Error::Invalid("sample extent"));
                }
                samples.push(SequenceSample {
                    bytes: &file[start..start + len],
                    dts: 0,
                    decode_duration: 0,
                    pts: 0,
                    duration: 0,
                    is_sync: sync.is_none(),
                    description_index: description as u32,
                });
                start += len;
            }
            previous_end = start;
        }
        first = next;
    }
    runs.end()?;
    if samples.len() != count {
        return Err(Error::Invalid("sample count"));
    }
    if out_of_order {
        // A later chunk can point back into an earlier mdat. Compare the
        // actual byte ranges without reordering the decode timeline. All
        // slices refer to this same file, with nonzero lengths checked above.
        // Monotone files need no additional table or sort.
        let mut order = Vec::new();
        order.try_reserve_exact(count).map_err(|_| Error::Limit)?;
        order.extend(0..count);
        order.sort_unstable_by_key(|&i| samples[i].bytes.as_ptr());
        for pair in order.windows(2) {
            if samples[pair[0]].bytes.as_ptr_range().end > samples[pair[1]].bytes.as_ptr() {
                return Err(Error::Invalid("overlapping chunks"));
            }
        }
    }
    if let Some(sync) = sync {
        let mut numbers = entries(sync, 4)?;
        let mut last = 0;
        while !numbers.0.is_empty() {
            let n = numbers.uint(4)?;
            if n <= last || n > count {
                return Err(Error::Invalid("sync sample index"));
            }
            samples[n - 1].is_sync = true;
            last = n;
        }
        if !samples[0].is_sync {
            return Err(Error::Unsupported("non-sync start"));
        }
    }
    let mut times = entries(table_required(table, b"stts")?, 8)?;
    let mut remaining = &mut samples[..];
    let mut dts = 0u64;
    while !times.0.is_empty() {
        let n = times.uint(4)?;
        let delta = times.uint(4)? as u32;
        if n == 0 || delta == 0 || n > remaining.len() {
            return Err(Error::Invalid("time to sample"));
        }
        let (run, rest) = remaining.split_at_mut(n);
        for sample in run {
            sample.dts = dts;
            sample.decode_duration = delta;
            sample.pts = dts;
            sample.duration = delta;
            dts += u64::from(delta); // At most MAX_SAMPLES × u32::MAX.
        }
        remaining = rest;
    }
    if !remaining.is_empty() {
        return Err(Error::Invalid("media duration or sample count"));
    }
    Ok(samples)
}

#[cfg(test)]
mod chunk_order_tests {
    use super::*;

    fn table(offsets: [u32; 3]) -> Vec<u8> {
        let mut table = Vec::new();
        let mut push = |kind: &[u8; 4], words: &[u32]| {
            table.extend_from_slice(&(12u32 + 4 * words.len() as u32).to_be_bytes());
            table.extend_from_slice(kind);
            table.extend_from_slice(&[0; 4]);
            for word in words {
                table.extend_from_slice(&word.to_be_bytes());
            }
        };
        push(b"stsz", &[2, 3]);
        push(b"stco", &[3, offsets[0], offsets[1], offsets[2]]);
        push(b"stsc", &[1, 1, 1, 1]);
        push(b"stts", &[1, 3, 10]);
        table
    }

    #[test]
    fn physical_order_is_independent_of_decode_order_but_ranges_must_be_disjoint() {
        let bytes = b"aaCC....bb";
        let media = [0..4, 8..10];
        let valid = index(bytes, &media, &table([0, 8, 2]), 1).unwrap();
        assert_eq!(valid[1].bytes, b"bb");
        assert_eq!(valid[2].bytes, b"CC");
        assert_eq!(valid[2].dts, 20);
        for offsets in [[0, 8, 0], [0, 8, 1], [2, 8, 1]] {
            assert!(matches!(
                index(bytes, &media, &table(offsets), 1),
                Err(Error::Invalid("overlapping chunks"))
            ));
        }
        for offsets in [[0, 8, 3], [0, 8, 4], [0, 9, 2]] {
            assert!(index(bytes, &media, &table(offsets), 1).is_err());
        }
    }
}
