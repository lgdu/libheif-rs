// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{
    Error, Reader, Result, SampleEntry, SequenceMovie, VisualTrack, descriptions, identity, ticks,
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

pub(super) struct Header {
    pub(super) enabled: bool,
    pub(super) id: u32,
    pub(super) length: u64,
    pub(super) width: u32,
    pub(super) height: u32,
}

pub(super) fn header(data: &[u8], fragmented: bool) -> Result<Header> {
    let mut r = Reader(data);
    // Bit 3 is a presentation flag (ISO aspect ratio or QuickTime
    // poster membership). It never changes the encoded sample dimensions.
    let (version, flags) = r.full(1, 15)?;
    r.take(if version == 1 { 16 } else { 8 })?;
    let id = r.uint(4)? as u32;
    if id == 0 {
        return Err(Error::Unsupported("missing track ID"));
    }
    r.take(4)?;
    let length = length(&mut r, version)?;
    r.take(16)?;
    identity(&mut r)?;
    let width = r.uint(4)? as u32;
    let height = r.uint(4)? as u32;
    r.end()?;
    if length == 0 && !fragmented {
        return Err(Error::Invalid("track dimensions or duration"));
    }
    Ok(Header {
        enabled: flags & 1 != 0,
        id,
        length,
        width,
        height,
    })
}

fn role(
    codec: [u8; 4],
    master: Option<u32>,
    handler: [u8; 4],
    aux_type: Option<&[u8]>,
) -> Result<SequenceTrackKind> {
    if matches!(&handler, b"pict" | b"vide") && master.is_none() && aux_type.is_none() {
        return Ok(SequenceTrackKind::Picture);
    }
    if &handler != b"auxv" {
        return Err(Error::Unsupported("picture track reference"));
    }
    let master = master.ok_or(Error::Missing("auxiliary reference"))?;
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
    movie: &SequenceMovie<'a>,
    requested: Option<u32>,
) -> Result<VisualTrack<'a, E>> {
    select_inner(movie, requested, None, Mode::Edited)
}

// Older writers used pict+auxl for coverage without an auxi declaration.
// Validate the entire two-node graph here. The item and track ID spaces
// are independent, so the proof must use the two physical sample ranges.
pub(super) fn legacy_alpha<'a>(movie: &SequenceMovie<'a>) -> Result<super::AvifTrack<'a>> {
    let tracks = movie.tracks();
    if tracks.len() != 2
        || tracks.iter().any(|t| {
            !t.enabled
                || &t.handler != b"pict"
                || t.descriptions().len() != 1
                || &t.descriptions()[0].kind != b"av01"
        })
    {
        return Err(Error::Unsupported("legacy AVIF track layout"));
    }
    let (color, mask) = if tracks[0].references().is_empty() {
        (&tracks[0], &tracks[1])
    } else {
        (&tracks[1], &tracks[0])
    };
    if !color.references().is_empty()
        || mask.references().len() != 1
        || mask.target(b"auxl") != Some(color.id)
    {
        return Err(Error::Invalid("legacy AVIF track references"));
    }

    let picture: super::AvifTrack<'_> =
        select_inner(movie, Some(color.id), Some(mask.id), Mode::Edited)?;
    let alpha = picture
        .alpha_track()
        .ok_or(Error::Missing("legacy AVIF Alpha"))?;
    let index = crate::ImageIndex::parse(movie.file)?;
    let primary = index.primary_id();
    let child = index
        .alpha_image_id(primary)?
        .ok_or(Error::Missing("legacy AVIF Alpha item"))?;
    if index.images().count() != 2
        || index
            .references()
            .filter(|r| matches!(&r.kind, b"prem" | b"auxl" | b"thmb"))
            .count()
            != 1
        || picture.monochrome()
    {
        return Err(Error::Invalid("legacy AVIF image layout"));
    }
    for (id, track) in [(primary, &picture), (child, alpha)] {
        let first = track.samples()[0];
        let item = index.shared_av1_item(id, first.bytes)?;
        let expected =
            (id == child).then_some(b"urn:mpeg:mpegB:cicp:systems:auxiliary:alpha".as_slice());
        if !first.is_sync
            || track.sample_in_output_order(0) != Some(0)
            || item.auxiliary_type != expected
            || item.has_transform
            || item.av1_operating_point.is_some()
            || item.av1_spatial_layer.is_some()
            || item.av1_config != Some(track.av1_config)
            || (item.width, item.height) != (track.width, track.height)
        {
            return Err(Error::Invalid("legacy AVIF item and sample mismatch"));
        }
    }
    Ok(picture)
}

impl<'a> SequenceMovie<'a> {
    /// First-pass HEVC display with an independently sampled Alpha channel.
    /// Keep the tracks separate so decoders expecting one-to-one samples
    /// never receive an unaligned auxiliary. The caller must intersect the
    /// two presentation timelines and check dimensions for each interval.
    pub fn heic_display_tracks(
        &self,
        id: u32,
    ) -> Result<(super::HeicTrack<'a>, Option<super::HeicTrack<'a>>)> {
        let mut picture = select_inner(self, Some(id), None, Mode::Display)?;
        let alpha = picture.alpha.take().map(|t| *t);
        Ok((picture, alpha))
    }

    /// Select physical media for the C API. Validate edit box structure
    /// without constructing the Rust presentation graph first: the C API
    /// ignores even a dwell-only or all-gap program and plays the media.
    pub fn media_track(&self, id: u32) -> Result<super::MixedTrack<'a>> {
        select_inner(self, Some(id), None, Mode::Media)
    }

    /// External decoder input may consist of HEVC access unit delimiters
    /// alone. Without parameter sets never deliver coded data to a plugin.
    #[doc(hidden)]
    pub fn plugin_media_track(&self, id: u32) -> Result<super::MixedTrack<'a>> {
        let track: super::MixedTrack<'_> = select_inner(self, Some(id), None, Mode::Plugin)?;
        for lane in [
            Some(&track),
            track.alpha.as_deref(),
            track.depth.as_deref(),
            track.thumbnail.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            for (i, sample) in lane.samples().iter().enumerate() {
                let Some(super::VisualEntry::Hevc(v)) = lane.sample_entry(i) else {
                    continue;
                };
                if v.config_nals().is_empty() {
                    crate::nal::scan(sample.bytes, v.nal_length_size, |unit| {
                        if unit.starts_with(&[70, 1]) {
                            Ok(())
                        } else {
                            Err(Error::Invalid("HEVC sample without parameter sets"))
                        }
                    })?;
                }
            }
        }
        Ok(track)
    }
}

impl<'a, E> VisualTrack<'a, E> {
    /// Original auxiliary URN, including codec-specific alpha identifiers.
    pub fn auxiliary_urn(&self) -> Option<&'a str> {
        std::str::from_utf8(self.descriptions.first()?.aux_type?.strip_suffix(&[0])?).ok()
    }
}

#[derive(PartialEq)]
enum Mode {
    Edited,
    Display,
    Media,
    Plugin,
}

fn select_inner<'a, E: SampleEntry<'a>>(
    movie: &SequenceMovie<'a>,
    requested: Option<u32>,
    legacy: Option<u32>,
    mode: Mode,
) -> Result<VisualTrack<'a, E>> {
    select_source(movie, requested, legacy, mode, None)
}

pub(super) fn reader<'a>(
    movie: &SequenceMovie<'a>,
    id: u32,
    index: &super::ReaderPacketIndex,
) -> Result<super::MixedTrack<'a>> {
    select_source(movie, Some(id), None, Mode::Media, Some(index))
}

fn select_source<'a, E: SampleEntry<'a>>(
    movie: &SequenceMovie<'a>,
    requested: Option<u32>,
    legacy: Option<u32>,
    mode: Mode,
    source: Option<&super::ReaderPacketIndex>,
) -> Result<VisualTrack<'a, E>> {
    let selected = if let Some(id) = requested {
        movie.track(id).ok_or(Error::Missing("track ID"))?
    } else {
        let mut main = movie.tracks().iter().filter(|t| t.primary());
        let t = main.next().ok_or(Error::Missing("picture track"))?;
        if main.next().is_some() {
            return Err(Error::Unsupported("ambiguous sequence track"));
        }
        t
    };
    if !selected.enabled || !matches!(&selected.handler, b"pict" | b"vide" | b"auxv") {
        return Err(Error::Unsupported("not an enabled visual track"));
    }
    let movie_timescale = movie.timescale;
    let movie_duration = movie.duration;
    let audio_ids = movie
        .tracks()
        .iter()
        .filter(|t| &t.handler == b"soun")
        .map(|t| t.id)
        .collect();
    let (mut color, mut alpha, mut depth) = (None, None, None);
    let mut thumbnail = None;
    let prem = selected.target(b"prem");
    for t in movie.tracks() {
        let id = t.id;
        let master = t.target(b"auxl");
        let is_thumbnail = t.target(b"thmb") == Some(selected.id);
        if id != selected.id && master != Some(selected.id) && !is_thumbnail {
            continue;
        }
        let (width, height) = (t.width, t.height);
        if width == 0 || height == 0 {
            return Err(Error::Invalid("visual track dimensions"));
        }
        let (timescale, duration, length) = (t.timescale, t.duration, t.track_duration);
        let table = t.table;
        t.local()?;
        let mut desc = descriptions::<E>(t, mode == Mode::Plugin)?;
        let codec = t.descriptions()[0].kind;
        let kind = if legacy == Some(id) {
            if desc[0].aux_type.is_some() {
                return Err(Error::Invalid("legacy AVIF auxiliary type"));
            }
            SequenceTrackKind::Alpha {
                master: selected.id,
            }
        } else {
            role(codec, master, t.handler, desc[0].aux_type)?
        };
        let slot = if id == selected.id {
            &mut color
        } else {
            match kind {
                SequenceTrackKind::Picture if is_thumbnail => &mut thumbnail,
                SequenceTrackKind::Picture => {
                    return Err(Error::Invalid("unexpected picture track"));
                }
                SequenceTrackKind::Alpha { .. } => &mut alpha,
                SequenceTrackKind::Depth { .. } => &mut depth,
            }
        };
        if slot.is_some() {
            return Err(Error::Unsupported("ambiguous sequence track"));
        }
        if desc.iter().any(|d| d.aux_type != desc[0].aux_type) {
            return Err(Error::Invalid("auxiliary type change"));
        }
        // libheif's rav1e and SVT encoders can promote monochrome coverage
        // to 4:2:0. Only a typed auxv Alpha may use Y from such a track.
        // Leave legacy inference, depth and other codecs monochrome-only.
        let luma_alpha = matches!(kind, SequenceTrackKind::Alpha { .. })
            && desc[0].aux_type.is_some()
            && desc.iter().all(|d| d.entry.av1_420());
        if kind != SequenceTrackKind::Picture
            && !luma_alpha
            && desc.iter().any(|d| !d.entry.monochrome())
        {
            return Err(Error::Unsupported("non-monochrome auxiliary track"));
        }
        let (samples, composition) = match source {
            Some(index) => index.samples(t)?,
            None => movie.sample_index(t, 0, true)?,
        };
        let stsd_count = desc.len();
        let mut runs = super::hevc::Runs::default();
        let initial = runs.select(&mut desc, &samples[0], (width, height))?;
        desc[initial].entry.index_dependencies(table, samples.len());
        let mut switches = Vec::new();
        let mut previous = initial;
        for (i, next) in samples.iter().enumerate().skip(1) {
            let current = runs.select(&mut desc, next, (width, height))?;
            if previous != current {
                // Never feed references from a previous configuration to the
                // new decoder, even if stsd itself still names the same entry.
                // An AVC description may start in decode order with an IDR
                // that has a later presentation time than its own leading
                // pictures. Check the bitstream before trusting the sync flag.
                let entry = &desc[current].entry;
                if !next.is_sync
                    || composition.input_end(i - 1) != i
                    || (composition.rank(i) != i
                        && (entry.hevc().is_some()
                            || match entry.avc() {
                                Some(avc) => !avc.picture(next.bytes)?.can_restart(true),
                                None => false,
                            }))
                {
                    return Err(Error::Invalid("dependent sample description switch"));
                }
                switches.try_reserve(1).map_err(|_| Error::Limit)?;
                switches.push((i as u32, current as u32));
                previous = current;
            }
        }
        let (plays, presentation) = if matches!(mode, Mode::Media | Mode::Plugin) {
            t.libheif_passes(movie_timescale, movie_duration)?;
            (
                SequencePlays::Finite(1),
                super::edits::Presentation::plain(timescale, duration, &samples, &composition)?,
            )
        } else {
            super::edits::playback(t, movie_timescale, &samples, &composition)?
        };
        *slot = Some(VisualTrack {
            id,
            handler: t.handler,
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
            initial,
            stsd_count,
            switches,
            samples: std::sync::Arc::new(samples),
            presentation,
            composition: std::sync::Arc::new(composition),
            alpha: None,
            depth: None,
            premultiplied: false,
            thumbnail: None,
            audio_ids: Vec::new(),
            source_file: movie.file,
            reader: None,
        });
    }
    let mut picture = color.ok_or(Error::Missing("picture track"))?;
    for aux in [&alpha, &depth].into_iter().flatten() {
        let master = match aux.kind {
            SequenceTrackKind::Alpha { master } | SequenceTrackKind::Depth { master } => master,
            SequenceTrackKind::Picture => unreachable!(),
        };
        let independent =
            mode == Mode::Display && matches!(aux.kind, SequenceTrackKind::Alpha { .. });
        let timing_ok = if independent {
            picture.plays == aux.plays
                && picture.track_duration == aux.track_duration
                && u128::from(picture.pass_duration(0)) * u128::from(aux.presentation_timescale())
                    == u128::from(aux.pass_duration(0))
                        * u128::from(picture.presentation_timescale())
        } else {
            aligned_timing(&picture, aux)
                && (0..picture.samples.len()).all(|i| {
                    picture.sample_dimensions(picture.composition.physical(i))
                        == aux.sample_dimensions(aux.composition.physical(i))
                })
        };
        if master != picture.id
            || (picture.width, picture.height) != (aux.width, aux.height)
            || !timing_ok
        {
            return Err(Error::Invalid("auxiliary reference or timing"));
        }
    }
    if let Some(t) = thumbnail {
        if t.width > picture.width || t.height > picture.height || !aligned_timing(&picture, &t) {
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
