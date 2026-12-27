// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_core::{
    FileType, HeicTrack, HevcEntry, ItemError, PrimaryItem, SequenceLimits, grid_crop,
};
use std::{borrow::Cow, fmt::Write};

/// A still or the first presentation pass of an opaque HEVC image sequence.
#[derive(Debug)]
pub struct Plan<'a> {
    /// Flush and recreate the decoder between segments, even if their codec
    /// strings match. Parameter sets may have changed.
    pub segments: Vec<Segment<'a>>,
}

/// One decoder configuration and its consecutive access units.
#[derive(Debug)]
pub struct Segment<'a> {
    pub codec: String,
    /// The hvcC payload. Pass this to VideoDecoderConfig.description to
    /// select length-prefixed HEVC samples, keeping parameter sets out of band.
    pub description: &'a [u8],
    /// Expected dimensions after HEVC conformance cropping, before clap.
    pub width: u32,
    pub height: u32,
    /// Optional top-left visible width and height after decoding.
    pub crop: Option<(u32, u32)>,
    /// Decode order. With B pictures, timestamps need not be increasing.
    pub chunks: Vec<Chunk<'a>>,
}

/// One length-prefixed access unit. Times are in integer microseconds.
#[derive(Debug)]
pub struct Chunk<'a> {
    pub data: Cow<'a, [u8]>,
    pub key: bool,
    pub timestamp: i64,
    /// Zero for a still. For movies, adjacent display intervals share a
    /// rounded endpoint to avoid drift at fractional frame rates.
    pub duration: u64,
}

type Result<T> = std::result::Result<T, ItemError>;
use ItemError::{Invalid, Limit, Missing, Unsupported};

// Also count repeated/overlapping extents and configurations against this
// budget. The JS consumer may copy each one into a separate browser buffer.
pub(crate) const MAX_INPUT: usize = 256 << 20;
pub(crate) const LIMITS: SequenceLimits = SequenceLimits {
    max_sequence_frames: 100_000,
    max_index_bytes: 16 << 20,
};

/// Build WebCodecs input for the primary hvc1 item or, if `movie` is true,
/// the unique enabled HEVC sequence. No codec or browser is required.
/// This validates the container and NAL framing. The browser must still
/// support the specified profile and validate the elementary stream.
pub fn plan(file: &[u8], movie: bool) -> Result<Plan<'_>> {
    if file.len() > MAX_INPUT {
        return Err(Limit);
    }
    if movie {
        sequence(&HeicTrack::parse_with_limits(file, LIMITS)?)
    } else {
        let ty = FileType::parse(file).map_err(|_| Invalid("file type"))?;
        if !std::iter::once(ty.major_brand)
            .chain(ty.compatible_brands())
            .any(|b| matches!(&b, b"heic" | b"heix" | b"mif1"))
        {
            return Err(Unsupported("HEIC brand"));
        }
        still(PrimaryItem::parse(file)?)
    }
}

// ISO/IEC 14496-15 HEVC codecs parameter. Compatibility flag i is bit i
// of the printed number, whereas the record stores flag 0 first (MSB).
fn codec(entry: &HevcEntry<'_>) -> String {
    let h = entry.hevc_config;
    let space = ["", "A", "B", "C"][usize::from(h[1] >> 6)];
    let profile = h[1] & 31;
    let flags = u32::from_be_bytes([h[2], h[3], h[4], h[5]]).reverse_bits();
    let tier = if h[1] & 32 == 0 { 'L' } else { 'H' };
    let mut name = format!("hvc1.{space}{profile}.{flags:X}.{tier}{}", h[12]);
    let constraints = &h[6..12];
    if let Some(last) = constraints.iter().rposition(|&b| b != 0) {
        for b in &constraints[..=last] {
            write!(name, ".{b:02X}").unwrap();
        }
    }
    name
}

impl<'a> Segment<'a> {
    fn new(entry: &HevcEntry<'a>, (width, height): (u32, u32), count: usize) -> Result<Self> {
        match width.checked_mul(height) {
            Some(0) => return Err(Invalid("HEVC image size")),
            Some(1..=142_606_336) => (),
            _ => return Err(Limit),
        }
        let mut chunks = Vec::new();
        chunks.try_reserve_exact(count).map_err(|_| Limit)?;
        Ok(Self {
            codec: codec(entry),
            description: entry.hevc_config,
            width,
            height,
            crop: None,
            chunks,
        })
    }
}

fn aperture(width: u32, height: u32, clap: &[u8]) -> Result<(u32, u32)> {
    let (x, y, w, h) = grid_crop(width, height, clap)?;
    // grid_crop follows libheif's rounding and clipping. Also require the
    // exact rational rectangle to equal this integer top-left rectangle.
    let word = |i: usize| u32::from_be_bytes(clap[i..i + 4].try_into().unwrap());
    for (i, full, size) in [(0, width, w), (8, height, h)] {
        if (x, y) != (0, 0)
            || size.checked_mul(word(i + 4)) != Some(word(i))
            || i64::from(word(i + 16) as i32) * 2
                != (i64::from(size) - i64::from(full)) * i64::from(word(i + 20))
        {
            return Err(Unsupported("non-integral or shifted HEVC crop"));
        }
    }
    Ok((w, h))
}

fn still(item: PrimaryItem<'_>) -> Result<Plan<'_>> {
    if &item.kind != b"hvc1" {
        return Err(Unsupported("WebCodecs primary item type"));
    }
    if item.has_auxiliary || item.auxiliary_type.is_some() {
        return Err(Unsupported("HEVC auxiliary image"));
    }
    let (x, y) = item.pixel_aspect_ratio_or_default();
    if item.has_orientation || x == 0 || x != y {
        return Err(Unsupported("HEVC orientation or pixel aspect ratio"));
    }
    let config = item.hevc_config.ok_or(Missing("hvcC"))?;
    if config.len() > MAX_INPUT.saturating_sub(item.data.len()) {
        return Err(Limit);
    }
    let entry = HevcEntry::parse(config)?;
    let mut segment = Segment::new(&entry, (item.width, item.height), 1)?;
    if let Some(clap) = item.clean_aperture {
        segment.crop = Some(aperture(item.width, item.height, clap)?);
    }
    if !entry.is_irap(&item.data)? {
        return Err(Invalid("dependent HEVC still"));
    }
    segment.chunks.push(Chunk {
        data: item.data,
        key: true,
        timestamp: 0,
        duration: 0,
    });
    Ok(Plan {
        segments: vec![segment],
    })
}

fn micros(ticks: u64, scale: u32) -> Result<u64> {
    let scale = u128::from(scale);
    let us = (u128::from(ticks) * 1_000_000 + scale / 2) / scale;
    if us > (1 << 53) - 1 {
        return Err(Limit); // Number.MAX_SAFE_INTEGER
    }
    Ok(us as u64)
}

fn timing(track: &HeicTrack<'_>, index: usize) -> Result<(i64, u64)> {
    let rank = track.output_index(index).ok_or(Missing("HEVC picture"))?;
    let frame = track.frame_timing(rank).ok_or(Missing("HEVC frame"))?;
    let end = frame
        .pts
        .checked_add(u64::from(frame.duration))
        .ok_or(Limit)?;
    let last = rank + 1 == track.samples().len();
    if frame.sample_index != index
        || track.frame_is_reverse(rank)
        || track.frame_ends_edit(rank) != last
        || (rank == 0 && frame.pts != 0)
        || (last && end != track.pass_duration(0))
    {
        return Err(Unsupported("HEVC edit list"));
    }
    let start = micros(frame.pts, track.presentation_timescale())?;
    let end = micros(end, track.presentation_timescale())?;
    if end <= start {
        return Err(Unsupported("sub-microsecond HEVC frame"));
    }
    Ok((start as i64, end - start))
}

pub(crate) fn sequence<'a>(track: &HeicTrack<'a>) -> Result<Plan<'a>> {
    if track.alpha_track().is_some() || track.depth_track().is_some() {
        return Err(Unsupported("HEVC auxiliary track"));
    }
    let mut remaining = MAX_INPUT;
    channel(track, &mut remaining)
}

// The standalone software backend also plans the validated coverage track.
// Repeated descriptions and samples of both streams share a byte budget.
pub(crate) fn channel<'a>(track: &HeicTrack<'a>, remaining: &mut usize) -> Result<Plan<'a>> {
    let samples = track.samples();
    if track.pass_frame_count(0) != samples.len() {
        return Err(Unsupported("HEVC edits or decode-only samples"));
    }
    let mut segments = Vec::new();
    let mut start = 0;
    while start < samples.len() {
        let range = track.description_range(start).ok_or(Missing("HEVC run"))?;
        let entry = track.sample_entry(start).ok_or(Missing("hvcC"))?;
        let size = track
            .sample_dimensions(start)
            .ok_or(Missing("HEVC dimensions"))?;
        *remaining = remaining
            .checked_sub(entry.hevc_config.len())
            .ok_or(Limit)?;
        let mut segment = Segment::new(entry, size, range.len())?;
        for i in range.clone() {
            let sample = samples[i];
            *remaining = remaining.checked_sub(sample.bytes.len()).ok_or(Limit)?;
            // stss can be absent or inaccurate. Classify every access unit
            // by its actual slices before asking WebCodecs for a fresh start.
            let key = entry.is_irap(sample.bytes)?;
            if i == start && !key {
                return Err(Invalid("dependent HEVC decoder start"));
            }
            let (timestamp, duration) = timing(track, i)?;
            segment.chunks.push(Chunk {
                data: Cow::Borrowed(sample.bytes),
                key,
                timestamp,
                duration,
            });
        }
        segments.try_reserve(1).map_err(|_| Limit)?;
        segments.push(segment);
        start = range.end;
    }
    Ok(Plan { segments })
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
