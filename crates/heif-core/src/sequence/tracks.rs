// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{
    AvifTrack, Boxes, Error, Range, Reader, Result, clock, description, full, identity, index,
    only, optional, required, ticks,
};

/// Track role after resolving the sample entry and track references.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AvifTrackKind {
    Picture,
    Alpha { master: u32 },
    Depth { master: u32 },
}

/// Number of presentations of the complete media segment. Finite counts
/// include the first presentation. No samples are duplicated in the index.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SequencePlays {
    Finite(u64),
    Infinite,
}

pub(super) fn length(r: &mut Reader<'_>, version: u8) -> Result<u64> {
    let n = ticks(r, version)?;
    Ok(if version == 0 && n == u64::from(u32::MAX) {
        u64::MAX
    } else {
        n
    })
}

struct Header {
    id: u32,
    length: u64,
    width: u32,
    height: u32,
}

fn header(data: &[u8]) -> Result<Header> {
    let mut r = Reader(data);
    let (version, flags) = r.full(1, 7)?;
    r.take(if version == 1 { 16 } else { 8 })?;
    let id = r.uint(4)? as u32;
    if id == 0 || flags & 1 == 0 {
        return Err(Error::Unsupported("missing or disabled track"));
    }
    r.take(4)?;
    let length = length(&mut r, version)?;
    r.take(16)?;
    identity(&mut r)?;
    let width = r.uint(4)? as u32;
    let height = r.uint(4)? as u32;
    r.end()?;
    if length == 0 || (width | height) & 65535 != 0 {
        return Err(Error::Invalid("track dimensions or duration"));
    }
    Ok(Header {
        id,
        length,
        width: width >> 16,
        height: height >> 16,
    })
}

fn playback(trak: &[u8], length: u64) -> Result<(SequencePlays, u64)> {
    let Some(edts) = optional(trak, b"edts")? else {
        if length == u64::MAX {
            return Err(Error::Unsupported("unknown track length without edit list"));
        }
        return Ok((SequencePlays::Finite(1), length));
    };
    let mut r = Reader(required(edts, b"elst")?);
    let (v, repeat) = r.full(1, 1)?;
    if r.uint(4)? != 1 {
        return Err(Error::Unsupported("multiple edits"));
    }
    let segment = ticks(&mut r, v)?;
    if segment == 0 || ticks(&mut r, v)? != 0 || r.uint(4)? != 65536 {
        return Err(Error::Unsupported("edit range or rate"));
    }
    r.end()?;
    let plays = if repeat == 1 && length == u64::MAX {
        SequencePlays::Infinite
    } else if length == u64::MAX || length % segment != 0 || (repeat == 0 && length != segment) {
        return Err(Error::Unsupported("partial sequence edit"));
    } else {
        SequencePlays::Finite(length / segment)
    };
    Ok((plays, segment))
}

fn role(trak: &[u8], handler: [u8; 4], aux_type: Option<&[u8]>) -> Result<AvifTrackKind> {
    let refs = optional(trak, b"tref")?;
    if &handler == b"pict" && refs.is_none() && aux_type.is_none() {
        return Ok(AvifTrackKind::Picture);
    }
    if &handler != b"auxv" {
        return Err(Error::Unsupported("picture track reference"));
    }
    let mut target = Reader(only(
        refs.ok_or(Error::Missing("auxiliary reference"))?,
        b"auxl",
    )?);
    let master = target.uint(4)? as u32;
    target.end()?;
    match aux_type {
        Some(b"urn:mpeg:mpegB:cicp:systems:auxiliary:alpha\0") => {
            Ok(AvifTrackKind::Alpha { master })
        }
        Some(b"urn:mpeg:mpegB:cicp:systems:auxiliary:depth\0") => {
            Ok(AvifTrackKind::Depth { master })
        }
        _ => Err(Error::Unsupported("auxiliary track type")),
    }
}

// Starting at zero, equal rational sample deltas imply equal PTS. Use
// u64 products of u32 fields even when the clocks are different.
fn aligned(a: &AvifTrack<'_>, b: &AvifTrack<'_>) -> bool {
    a.width == b.width
        && a.height == b.height
        && a.plays == b.plays
        && a.track_duration == b.track_duration
        && a.samples.len() == b.samples.len()
        && a.samples.iter().zip(&b.samples).all(|(x, y)| {
            u64::from(x.duration) * u64::from(b.timescale)
                == u64::from(y.duration) * u64::from(a.timescale)
        })
}

pub(super) fn select<'a>(
    file: &'a [u8],
    moov: &'a [u8],
    media: &[Range<usize>],
) -> Result<AvifTrack<'a>> {
    let (movie_timescale, movie_duration) = clock(required(moov, b"mvhd")?, true)?;
    let mut ids = Vec::new();
    let mut audio_ids = Vec::new();
    let (mut color, mut alpha, mut depth) = (None, None, None);
    let mut longest = 0;
    for entry in Boxes::new(moov) {
        let b = entry?;
        if &b.kind != b"trak" {
            continue;
        }
        if ids.len() >= 32 {
            return Err(Error::Limit);
        }
        let trak = b.payload;
        let Header {
            id,
            length,
            width,
            height,
        } = header(required(trak, b"tkhd")?)?;
        if ids.contains(&id) {
            return Err(Error::Unsupported("duplicate sequence track ID"));
        }
        ids.push(id);
        longest = longest.max(length);
        let mdia = required(trak, b"mdia")?;
        let mut handler = full(required(mdia, b"hdlr")?)?;
        handler.take(4)?;
        let handler_type = handler.fourcc()?;
        handler.take(12)?;
        match &handler_type {
            b"soun" => {
                // The audio track can outlast the visual track. Never use
                // its samples or its duration to extend the picture stream.
                if optional(trak, b"tref")?.is_some() {
                    return Err(Error::Unsupported("audio track reference"));
                }
                audio_ids.push(id);
                continue;
            }
            b"pict" | b"auxv" => {}
            _ => return Err(Error::Unsupported("sequence handler")),
        }
        if width == 0 || height == 0 {
            return Err(Error::Invalid("visual track dimensions"));
        }
        let (plays, segment) = playback(trak, length)?;
        let (timescale, duration) = clock(required(mdia, b"mdhd")?, false)?;
        // Rounding one media pass to the movie clock can cost less than one tick.
        if (u128::from(duration) * u128::from(movie_timescale))
            .abs_diff(u128::from(segment) * u128::from(timescale))
            >= u128::from(timescale)
        {
            return Err(Error::Invalid("track duration"));
        }
        let minf = required(mdia, b"minf")?;
        let mut refs = full(required(required(minf, b"dinf")?, b"dref")?)?;
        if refs.uint(4)? != 1 || only(refs.0, b"url ")? != [0, 0, 0, 1] {
            return Err(Error::Unsupported("external media"));
        }
        let table = required(minf, b"stbl")?;
        let desc = description(required(table, b"stsd")?, width, height)?;
        let kind = role(trak, handler_type, desc.aux_type)?;
        let slot = match kind {
            AvifTrackKind::Picture => &mut color,
            AvifTrackKind::Alpha { .. } => &mut alpha,
            AvifTrackKind::Depth { .. } => &mut depth,
        };
        if slot.is_some() {
            return Err(Error::Unsupported("ambiguous sequence track"));
        }
        if kind != AvifTrackKind::Picture && desc.config[2] & 0x10 == 0 {
            return Err(Error::Unsupported("non-monochrome auxiliary track"));
        }
        *slot = Some(AvifTrack {
            id,
            kind,
            plays,
            track_duration: length,
            width,
            height,
            movie_timescale,
            movie_duration,
            timescale,
            duration,
            av1_config: desc.config,
            color: desc.color,
            samples: index(file, media, table, duration)?,
            alpha: None,
            depth: None,
            audio_ids: Vec::new(),
        });
    }
    let mut picture = color.ok_or(Error::Missing("picture track"))?;
    if longest != movie_duration {
        return Err(Error::Invalid("movie duration"));
    }
    for aux in [&alpha, &depth].into_iter().flatten() {
        let master = match aux.kind {
            AvifTrackKind::Alpha { master } | AvifTrackKind::Depth { master } => master,
            AvifTrackKind::Picture => unreachable!(),
        };
        if master != picture.id || !aligned(&picture, aux) {
            return Err(Error::Invalid("auxiliary reference or timing"));
        }
    }
    picture.alpha = alpha.map(Box::new);
    picture.depth = depth.map(Box::new);
    picture.audio_ids = audio_ids;
    Ok(picture)
}
