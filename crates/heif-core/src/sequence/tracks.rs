// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{
    Boxes, Error, Range, Reader, Result, SampleEntry, VisualTrack, clock, descriptions, full,
    identity, index, only, optional, required, table_required, ticks,
};

/// Track role after resolving the sample entry and track references.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SequenceTrackKind {
    Picture,
    Alpha { master: u32 },
    Depth { master: u32 },
}

/// Number of presentations of the edited timeline. Finite counts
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

fn role(
    codec: [u8; 4],
    refs: Option<&[u8]>,
    handler: [u8; 4],
    aux_type: Option<&[u8]>,
) -> Result<SequenceTrackKind> {
    if &handler == b"pict" && refs.is_none() && aux_type.is_none() {
        return Ok(SequenceTrackKind::Picture);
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
            Ok(SequenceTrackKind::Alpha { master })
        }
        Some(b"urn:mpeg:mpegB:cicp:systems:auxiliary:depth\0") => {
            Ok(SequenceTrackKind::Depth { master })
        }
        Some(b"urn:mpeg:hevc:2015:auxid:1\0") if &codec == b"hvc1" => {
            Ok(SequenceTrackKind::Alpha { master })
        }
        Some(b"urn:mpeg:hevc:2015:auxid:2\0") if &codec == b"hvc1" => {
            Ok(SequenceTrackKind::Depth { master })
        }
        _ => Err(Error::Unsupported("auxiliary track type")),
    }
}

// Starting at zero, equal rational sample deltas imply equal PTS. Use
// u64 products of u32 fields even when the clocks are different.
fn aligned_timing<E>(a: &VisualTrack<'_, E>, b: &VisualTrack<'_, E>) -> bool {
    a.plays == b.plays
        && a.track_duration == b.track_duration
        && a.presentation
            .aligned(a.timescale, &b.presentation, b.timescale)
        && a.samples.len() == b.samples.len()
        && (0..a.samples.len()).all(|i| {
            let x = &a.samples[a.composition.physical(i)];
            let y = &b.samples[b.composition.physical(i)];
            u64::from(x.duration) * u64::from(b.timescale)
                == u64::from(y.duration) * u64::from(a.timescale)
        })
}

pub(super) fn select<'a, E: SampleEntry<'a>>(
    file: &'a [u8],
    moov: &'a [u8],
    media: &[Range<usize>],
) -> Result<VisualTrack<'a, E>> {
    let (movie_timescale, movie_duration) = clock(required(moov, b"mvhd")?, true)?;
    let mut ids = Vec::new();
    let mut audio_ids = Vec::new();
    let (mut color, mut alpha, mut depth) = (None, None, None);
    let mut thumbnail = None;
    let mut thumbnail_of = None;
    let mut prem = None;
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
        let (timescale, duration) = clock(required(mdia, b"mdhd")?, false)?;
        let minf = required(mdia, b"minf")?;
        let mut refs = full(required(required(minf, b"dinf")?, b"dref")?)?;
        if refs.uint(4)? != 1 || only(refs.0, b"url ")? != [0, 0, 0, 1] {
            return Err(Error::Unsupported("external media"));
        }
        let table = required(minf, b"stbl")?;
        let mut desc = descriptions::<E>(table_required(table, b"stsd")?, width, height)?;
        let mut refs = optional(trak, b"tref")?;
        // prem runs from picture to Alpha, opposite to the auxl link.
        if let (b"pict", Some(data)) = (&handler_type, refs) {
            if optional(data, b"prem")?.is_some() {
                let mut target = Reader(only(data, b"prem")?);
                prem = Some(target.uint(4)? as u32);
                target.end()?;
                refs = None;
            }
        }
        // A burst can carry another pict track referencing the main one via
        // thmb. Keep its index separate from synchronized decode dependencies.
        let is_thumbnail = &E::KIND == b"hvc1" && &handler_type == b"pict" && refs.is_some();
        if is_thumbnail {
            let mut target = Reader(only(refs.take().unwrap(), b"thmb")?);
            thumbnail_of = Some(target.uint(4)? as u32);
            target.end()?;
        }
        let kind = role(E::KIND, refs, handler_type, desc[0].aux_type)?;
        let slot = match kind {
            SequenceTrackKind::Picture if is_thumbnail => &mut thumbnail,
            SequenceTrackKind::Picture => &mut color,
            SequenceTrackKind::Alpha { .. } => &mut alpha,
            SequenceTrackKind::Depth { .. } => &mut depth,
        };
        if slot.is_some() {
            return Err(Error::Unsupported("ambiguous sequence track"));
        }
        if desc.iter().any(|d| d.aux_type != desc[0].aux_type) {
            return Err(Error::Invalid("auxiliary type change"));
        }
        if kind != SequenceTrackKind::Picture && desc.iter().any(|d| !d.entry.monochrome()) {
            return Err(Error::Unsupported("non-monochrome auxiliary track"));
        }
        let mut samples = index(file, media, table, desc.len())?;
        let composition = super::composition::parse(table, E::KIND, &mut samples, duration)?;
        let initial = samples[0].description_index as usize - 1;
        desc[initial].entry.index_dependencies(table, samples.len());
        let mut switches = Vec::new();
        for (i, w) in samples.windows(2).enumerate() {
            if w[0].description_index != w[1].description_index {
                // Do not feed reordered references from a different configuration.
                if !w[1].is_sync
                    || composition.input_end(i) != i + 1
                    || composition.rank(i + 1) != i + 1
                {
                    return Err(Error::Invalid("dependent sample description switch"));
                }
                switches.push(i + 1);
            }
        }
        let (plays, presentation) = super::edits::playback(
            trak,
            length,
            movie_timescale,
            timescale,
            duration,
            &samples,
            &composition,
        )?;
        *slot = Some(VisualTrack {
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
            color: desc[initial].color,
            descriptions: desc,
            switches,
            samples,
            presentation,
            composition,
            alpha: None,
            depth: None,
            premultiplied: false,
            thumbnail: None,
            audio_ids: Vec::new(),
        });
    }
    let mut picture = color.ok_or(Error::Missing("picture track"))?;
    if longest != movie_duration {
        return Err(Error::Invalid("movie duration"));
    }
    for aux in [&alpha, &depth].into_iter().flatten() {
        let master = match aux.kind {
            SequenceTrackKind::Alpha { master } | SequenceTrackKind::Depth { master } => master,
            SequenceTrackKind::Picture => unreachable!(),
        };
        if master != picture.id
            || (picture.width, picture.height) != (aux.width, aux.height)
            || !aligned_timing(&picture, aux)
        {
            return Err(Error::Invalid("auxiliary reference or timing"));
        }
    }
    if let Some(t) = thumbnail {
        if thumbnail_of != Some(picture.id)
            || t.width > picture.width
            || t.height > picture.height
            || !aligned_timing(&picture, &t)
        {
            return Err(Error::Invalid("thumbnail reference or timing"));
        }
        picture.thumbnail = Some(Box::new(t));
    }
    if let Some(id) = prem {
        if alpha.as_ref().map(|t| t.id) != Some(id) {
            return Err(Error::Invalid("prem reference must target the Alpha track"));
        }
        picture.premultiplied = true;
    }
    picture.alpha = alpha.map(Box::new);
    picture.depth = depth.map(Box::new);
    picture.audio_ids = audio_ids;
    Ok(picture)
}
