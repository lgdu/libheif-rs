// SPDX-License-Identifier: LGPL-3.0-or-later
//! Non-fragmented AVIF media timeline, independent of the still-image meta box.
use crate::boxes::{ItemError as Error, Reader, Result};
use crate::{Boxes, FileType, Nclx};
use std::ops::Range;

const MAX_SAMPLES: usize = 1_000_000;
const MAX_PACKET: usize = 256 << 20;

/// One compressed temporal unit, in presentation order. Times are integer
/// media ticks. The sync flag is the container's declaration, not a seek API.
#[derive(Clone, Copy, Debug)]
pub struct AvifSample<'a> {
    pub bytes: &'a [u8],
    pub pts: u64,
    pub duration: u32,
    pub is_sync: bool,
}

/// One enabled, self-contained AV1 picture track. The movie and track use
/// distinct clocks. Use `timescale` for sample PTS and duration.
#[derive(Debug)]
pub struct AvifTrack<'a> {
    pub id: u32,
    pub width: u32,
    pub height: u32,
    pub movie_timescale: u32,
    pub movie_duration: u64,
    pub timescale: u32,
    pub duration: u64,
    pub av1_config: &'a [u8],
    pub color: Option<Nclx>,
    samples: Vec<AvifSample<'a>>,
}

impl<'a> AvifTrack<'a> {
    /// Parse the `avis` track without selecting a primary item. Only a
    /// single `pict` track with one `av01` description, square pixels and
    /// no timeline or display transformation is supported. All sample
    /// ranges are checked before the index is returned.
    pub fn parse(file: &'a [u8]) -> Result<Self> {
        let ftyp = FileType::parse(file).map_err(|_| Error::Invalid("sequence ftyp"))?;
        if &ftyp.major_brand != b"avis" && !ftyp.compatible_brands().any(|b| &b == b"avis") {
            return Err(Error::Unsupported("AVIF sequence brand"));
        }
        let mut media = Vec::new();
        let mut movie = None;
        for (i, entry) in Boxes::new(file).enumerate() {
            let b = entry?;
            match &b.kind {
                b"moov" => set(&mut movie, b.payload)?,
                b"mdat" => {
                    if media.len() == 1024 {
                        return Err(Error::Limit);
                    }
                    media.push(b.payload_offset..b.payload_offset + b.payload.len());
                }
                b"moof" => return Err(Error::Unsupported("fragmented sequence")),
                b"ftyp" if i != 0 => {
                    return Err(Error::Invalid("duplicate ftyp"));
                }
                _ => {}
            }
        }
        let moov = movie.ok_or(Error::Missing("moov"))?;
        let (movie_timescale, movie_duration) = clock(required(moov, b"mvhd")?, true)?;
        let trak = required(moov, b"trak")?;
        let (id, length, width, height) = track_header(required(trak, b"tkhd")?)?;
        if length != movie_duration {
            return Err(Error::Unsupported("track and movie duration"));
        }
        if let Some(edts) = optional(trak, b"edts")? {
            identity_edit(required(edts, b"elst")?, length)?;
        }
        let mdia = required(trak, b"mdia")?;
        let (timescale, duration) = clock(required(mdia, b"mdhd")?, false)?;
        // Rounding to the movie clock can move the end by less than a tick.
        if (u128::from(duration) * u128::from(movie_timescale))
            .abs_diff(u128::from(length) * u128::from(timescale))
            >= u128::from(timescale)
        {
            return Err(Error::Invalid("track duration"));
        }
        let mut handler = full(required(mdia, b"hdlr")?)?;
        handler.take(4)?;
        if &handler.fourcc()? != b"pict" {
            return Err(Error::Unsupported("sequence handler"));
        }
        handler.take(12)?;
        let minf = required(mdia, b"minf")?;
        let mut refs = full(required(required(minf, b"dinf")?, b"dref")?)?;
        if refs.uint(4)? != 1 || only(refs.0, b"url ")? != [0, 0, 0, 1] {
            return Err(Error::Unsupported("external media"));
        }
        let table = required(minf, b"stbl")?;
        let (av1_config, color) = description(required(table, b"stsd")?, width, height)?;
        let samples = index(file, &media, table, duration)?;
        Ok(Self {
            id,
            width,
            height,
            movie_timescale,
            movie_duration,
            timescale,
            duration,
            av1_config,
            color,
            samples,
        })
    }

    /// Borrow the validated index. Compressed sample data stays in the file.
    pub fn samples(&self) -> &[AvifSample<'a>] {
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
    let mut found = None;
    for entry in Boxes::new(data) {
        let b = entry?;
        match &b.kind {
            b"mvex" | b"tref" | b"ctts" | b"cslg" | b"stz2" | b"sinf" | b"senc" | b"clap"
            | b"irot" | b"imir" | b"auxi" => {
                return Err(Error::Unsupported("sequence transformation or dependency"));
            }
            k if k == kind => {
                if k == b"trak" && found.is_some() {
                    return Err(Error::Unsupported("multiple sequence tracks"));
                }
                set(&mut found, b.payload)?;
            }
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
    let duration = ticks(&mut r, version)?;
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

fn track_header(data: &[u8]) -> Result<(u32, u64, u32, u32)> {
    let mut r = Reader(data);
    let (version, flags) = r.full(1, 7)?;
    r.take(if version == 1 { 16 } else { 8 })?;
    let id = r.uint(4)? as u32;
    if id == 0 || flags & 1 == 0 {
        return Err(Error::Unsupported("missing or disabled track"));
    }
    r.take(4)?;
    let duration = ticks(&mut r, version)?;
    r.take(16)?;
    identity(&mut r)?;
    let w = r.uint(4)? as u32;
    let h = r.uint(4)? as u32;
    r.end()?;
    if w == 0 || h == 0 || (w | h) & 65535 != 0 {
        return Err(Error::Unsupported("track dimensions"));
    }
    Ok((id, duration, w >> 16, h >> 16))
}

fn identity_edit(data: &[u8], length: u64) -> Result<()> {
    let mut r = Reader(data);
    let (v, _) = r.full(1, 0)?;
    if r.uint(4)? != 1
        || ticks(&mut r, v)? != length
        || ticks(&mut r, v)? != 0
        || r.uint(4)? != 65536
    {
        return Err(Error::Unsupported("edit list"));
    }
    r.end()
}

fn description(data: &[u8], width: u32, height: u32) -> Result<(&[u8], Option<Nclx>)> {
    let mut r = full(data)?;
    if r.uint(4)? != 1 {
        return Err(Error::Unsupported("multiple sample descriptions"));
    }
    let mut entry = Reader(only(r.0, b"av01")?);
    entry.take(6)?;
    if entry.uint(2)? != 1 {
        return Err(Error::Invalid("data reference index"));
    }
    entry.take(16)?;
    if entry.uint(2)? as u32 != width || entry.uint(2)? as u32 != height {
        return Err(Error::Unsupported("scaled sequence"));
    }
    entry.take(12)?;
    if entry.uint(2)? != 1 {
        return Err(Error::Unsupported("frames per visual sample"));
    }
    entry.take(36)?;
    let config = required(entry.0, b"av1C")?;
    if config.len() < 4 || config[0] != 0x81 || config.len() > MAX_PACKET {
        return Err(Error::Invalid("track av1C"));
    }
    config_obus(&config[4..])?;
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
    Ok((config, color))
}

// Config OBUs precede the first sample. Never let an embedded picture in
// av1C stand in for a missing display frame. Sizes use AV1 leb128.
fn config_obus(bytes: &[u8]) -> Result<()> {
    let mut r = Reader(bytes);
    let mut sequence = false;
    while !r.0.is_empty() {
        let header = r.uint(1)?;
        if header & 0x83 != 2 {
            return Err(Error::Invalid("config OBU header"));
        }
        match header >> 3 {
            1 if !sequence => sequence = true,
            5 | 15 => {} // Metadata and padding
            _ => return Err(Error::Unsupported("track config OBU")),
        }
        if header & 4 != 0 && r.uint(1)? & 7 != 0 {
            return Err(Error::Invalid("config OBU extension"));
        }
        let mut len = 0u64;
        for shift in (0..56).step_by(7) {
            let byte = r.uint(1)? as u64;
            len |= (byte & 127) << shift;
            if byte < 128 {
                break;
            }
            if shift == 49 {
                return Err(Error::Invalid("config OBU size"));
            }
        }
        r.take(usize::try_from(len).map_err(|_| Error::Limit)?)?;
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
    duration: u64,
) -> Result<Vec<AvifSample<'a>>> {
    let mut sizes = full(required(table, b"stsz")?)?;
    let fixed = sizes.uint(4)?;
    let count = sizes.uint(4)?;
    if count > MAX_SAMPLES || count > file.len() {
        return Err(Error::Limit);
    }
    if count == 0 || sizes.0.len() != if fixed == 0 { count * 4 } else { 0 } {
        return Err(Error::Invalid("sample sizes"));
    }
    let (offsets, size) = match (optional(table, b"stco")?, optional(table, b"co64")?) {
        (Some(data), None) => (data, 4),
        (None, Some(data)) => (data, 8),
        _ => return Err(Error::Invalid("chunk offset table")),
    };
    let mut offsets = entries(offsets, size)?;
    let chunks = offsets.0.len() / size;
    let mut runs = entries(required(table, b"stsc")?, 12)?;
    if chunks == 0 || chunks > count || runs.uint(4)? != 1 {
        return Err(Error::Invalid("first chunk"));
    }
    let sync = optional(table, b"stss")?;
    let mut samples = Vec::new();
    samples.try_reserve_exact(count).map_err(|_| Error::Limit)?;
    let mut first = 1;
    let mut previous_end = 0;
    while first <= chunks {
        let per_chunk = runs.uint(4)?;
        let description = runs.uint(4)?;
        let next = if runs.0.is_empty() {
            chunks + 1
        } else {
            runs.uint(4)?
        };
        if description != 1
            || per_chunk == 0
            || next <= first
            || next > chunks + 1
            || per_chunk > (count - samples.len()) / (next - first)
        {
            return Err(Error::Invalid("sample to chunk mapping"));
        }
        for _ in first..next {
            let mut start = offsets.uint(size)?;
            if start < previous_end {
                return Err(Error::Unsupported("overlapping or reordered chunks"));
            }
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
                samples.push(AvifSample {
                    bytes: &file[start..start + len],
                    pts: 0,
                    duration: 0,
                    is_sync: sync.is_none(),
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
    let mut times = entries(required(table, b"stts")?, 8)?;
    let mut remaining = &mut samples[..];
    let mut pts = 0u64;
    while !times.0.is_empty() {
        let n = times.uint(4)?;
        let delta = times.uint(4)? as u32;
        if n == 0 || delta == 0 || n > remaining.len() {
            return Err(Error::Invalid("time to sample"));
        }
        let (run, rest) = remaining.split_at_mut(n);
        for sample in run {
            sample.pts = pts;
            sample.duration = delta;
            pts += u64::from(delta); // At most MAX_SAMPLES × u32::MAX.
        }
        remaining = rest;
    }
    if !remaining.is_empty() || pts != duration {
        return Err(Error::Invalid("media duration or sample count"));
    }
    Ok(samples)
}
