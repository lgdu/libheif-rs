// SPDX-License-Identifier: LGPL-3.0-or-later
//! Packet-preserving audio. Edits select presentation intervals, not
//! byte ranges. Decoder preroll, description switches and tail padding stay
//! on the original media clock, independent of the visual playback loop.
use super::{Error, MAX_PACKET, Result, SequenceEditList, SequenceMuxer, Writer, mux};
use crate::sequence::{
    Boxes, Reader, SequenceEdit, SequenceMovie, SequenceSample, SequenceSamples, SequenceTrack,
    edits, full, optional, table_optional, table_required,
};

mod description;
mod tables;
pub use description::AudioDescription;
use tables::Layout;

const NORMAL: u32 = 1 << 16;

pub(crate) fn rescale(value: u64, from: u32, to: u32) -> Result<u64> {
    if from == 0 || to == 0 {
        return Err(Error::Invalid("audio timescale"));
    }
    let product = u128::from(value) * u128::from(to);
    if product % u128::from(from) != 0 {
        return Err(Error::Unsupported("inexact audio edit clock"));
    }
    u64::try_from(product / u128::from(from)).map_err(|_| Error::Limit)
}

fn check_segments(list: &[SequenceEdit], scale: u32, media: u32, end: u64) -> Result<()> {
    for e in list {
        if e.rate != NORMAL {
            return Err(Error::Unsupported("audio edit rate"));
        }
        if let Some(start) = e.media_time {
            if start >= end
                || u128::from(e.duration) * u128::from(media)
                    > u128::from(end - start) * u128::from(scale)
            {
                return Err(Error::Invalid("audio edit outside media"));
            }
        }
    }
    if !list.iter().any(|e| e.media_time.is_some()) {
        return Err(Error::Invalid("empty audio program"));
    }
    Ok(())
}

impl SequenceMovie<'_> {
    /// Read a non-repeating, normal-rate audio edit list. Durations use the
    /// movie clock, offsets use the original audio clock. An empty list means
    /// the whole track. A first offset can include both priming and a trim.
    pub fn audio_edits(&self, id: u32) -> Result<Vec<SequenceEdit>> {
        let t = self.track(id).ok_or(Error::Missing("audio track"))?;
        if self.timescale == 0 || &t.handler != b"soun" {
            return Err(Error::Invalid("not an audio track"));
        }
        let Some(edts) = optional(t.trak, b"edts")? else {
            // An unedited header may round either way by less than a movie tick.
            let declared = u128::from(t.track_duration) * u128::from(t.timescale);
            let media = u128::from(t.duration) * u128::from(self.timescale);
            if declared.abs_diff(media) >= u128::from(t.timescale) {
                return Err(Error::Invalid("audio track duration"));
            }
            return Ok(Vec::new());
        };
        let (list, total, repeat, open) = edits::read_list(edts, 0, t.duration, t.fragment_end)?;
        if open && list.len() == 1 {
            return Ok(Vec::new());
        }
        if repeat != 0 {
            return Err(Error::Unsupported("audio edit loop"));
        }
        if !rounded_end(t, self.timescale, &list) {
            if t.track_duration != total || total == u64::MAX {
                return Err(Error::Invalid("audio edit length"));
            }
            check_segments(&list, self.timescale, t.timescale, t.duration)?;
        }
        Ok(list)
    }

    pub(crate) fn audio_program(&self, id: u32) -> Result<(Vec<SequenceEdit>, u32)> {
        let mut list = self.audio_edits(id)?;
        let t = self.track(id).ok_or(Error::Missing("audio track"))?;
        if rounded_end(t, self.timescale, &list) {
            list[0].duration = t.duration - list[0].media_time.unwrap();
            return Ok((list, t.timescale));
        }
        Ok((list, self.timescale))
    }
}

// FFmpeg can round a single post-priming elst to nearest and round tkhd
// up. Only reconcile a disagreement or overhang when both fields match
// the actual end of the media. Never extend an unambiguous shorter edit.
fn rounded_end(t: &SequenceTrack<'_>, movie: u32, list: &[SequenceEdit]) -> bool {
    let [
        SequenceEdit {
            duration,
            media_time: Some(start),
            rate: NORMAL,
        },
    ] = list
    else {
        return false;
    };
    let ticks = u128::from(t.duration - start) * u128::from(movie);
    let hz = u128::from(t.timescale);
    (*duration != t.track_duration || u128::from(*duration) * hz > ticks)
        && u128::from(t.track_duration) == ticks.div_ceil(hz)
        && u128::from(*duration) == (ticks + hz / 2) / hz
}

// The physical access units stay in place, so roll recovery distances and
// sample-group runs can be preserved verbatim after validating their indices.
struct Recovery<'a> {
    descriptions: &'a [u8],
    runs: &'a [u8],
}

pub(super) fn validate_recovery(t: &SequenceTrack<'_>, count: usize) -> Result<()> {
    recovery(t, count).map(drop)
}

fn recovery<'a>(t: &SequenceTrack<'a>, count: usize) -> Result<Option<Recovery<'a>>> {
    let desc = table_optional(t.table, b"sgpd")?;
    let map = table_optional(t.table, b"sbgp")?;
    match (desc, map) {
        (None, None) => Ok(None),
        (Some(desc), Some(map)) => {
            let mut d = Reader(desc);
            let (version, _) = d.full(1, 0)?;
            let kind = d.fourcc()?;
            if !matches!(&kind, b"roll" | b"prol") || (version == 1 && d.uint(4)? != 2) {
                return Err(Error::Unsupported("audio sample group"));
            }
            let n = d.uint(4)?;
            if n == 0 || n > super::MAX_SAMPLES || d.0.len() != n * 2 {
                return Err(Error::Invalid("audio recovery descriptions"));
            }
            let mut m = full(map)?;
            if m.fourcc()? != kind {
                return Err(Error::Invalid("audio recovery type"));
            }
            let runs = m.uint(4)?;
            if runs > count || m.0.len() != runs * 8 {
                return Err(Error::Invalid("audio recovery runs"));
            }
            let mut left = count;
            for _ in 0..runs {
                let len = m.uint(4)?;
                if len == 0 || len > left || m.uint(4)? > n {
                    return Err(Error::Invalid("audio recovery index"));
                }
                left -= len;
            }
            if left != 0 {
                return Err(Error::Invalid("audio recovery coverage"));
            }
            Ok(Some(Recovery {
                descriptions: desc,
                runs: map,
            }))
        }
        _ => Err(Error::Unsupported("incomplete audio recovery group")),
    }
}

/// One audio access unit in decode order. The duration is in media ticks,
/// before any edits. Each sample selects a one-based description index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AudioSample<'a> {
    pub bytes: &'a [u8],
    pub duration: u32,
    pub description_index: u32,
    pub is_sync: bool,
}

impl<'a> AudioSample<'a> {
    /// An independently decodable packet using the first description.
    pub const fn new(bytes: &'a [u8], duration: u32) -> Self {
        Self {
            bytes,
            duration,
            description_index: 1,
            is_sync: true,
        }
    }
}

impl<'a> From<SequenceSample<'a>> for AudioSample<'a> {
    fn from(sample: SequenceSample<'a>) -> Self {
        Self {
            bytes: sample.bytes,
            duration: sample.decode_duration,
            description_index: sample.description_index,
            is_sync: sample.is_sync,
        }
    }
}

// Keep borrowed caller packets and parsed sample indexes in their original
// representation. Both use the same chunk/timing writer without a second
// full-length conversion buffer.
enum Packets<'a> {
    Source(Box<SequenceSamples<'a>>),
    Input(&'a [AudioSample<'a>]),
}

impl<'a> Packets<'a> {
    fn len(&self) -> usize {
        match self {
            Self::Source(p) => p.len(),
            Self::Input(p) => p.len(),
        }
    }

    fn iter(&self) -> impl Iterator<Item = AudioSample<'a>> {
        let mut walk = match self {
            Self::Source(p) => p.replay(),
            Self::Input(_) => None,
        };
        (0..self.len()).map(move |i| match self {
            Self::Source(p) => match &mut walk {
                Some(cursor) => cursor.next().expect("validated table").into(),
                None => p.indexed().expect("indexed track")[i].into(),
            },
            Self::Input(p) => p[i],
        })
    }
}

pub(crate) struct AudioPlan<'a> {
    stsd: &'a [u8],
    samples: Packets<'a>,
    layout: Layout,
    groups: Option<Recovery<'a>>,
    timescale: u32,
    duration: u64,
    length: u64,
    edits: Option<SequenceEditList>,
    pub(crate) bytes: usize,
}

impl<'a> AudioPlan<'a> {
    pub(crate) fn new(movie: &SequenceMovie<'a>, id: u32, scale: u32) -> Result<Self> {
        let t = movie.track(id).ok_or(Error::Missing("audio track"))?;
        if &t.handler != b"soun"
            || !t.enabled
            || !t.references().is_empty()
            || movie
                .tracks()
                .iter()
                .any(|s| s.references().iter().any(|r| r.target == id))
            || t.width != 0
            || t.height != 0
        {
            return Err(Error::Unsupported("disabled or linked audio track"));
        }
        let stsd = table_required(t.table, b"stsd")?;
        let descriptions = movie.audio_descriptions(id)?;
        let samples = movie.sample_iter(id)?;
        let groups = recovery(t, samples.len())?;
        let samples = Packets::Source(Box::new(samples));
        let (bytes, _, layout) = validate_packets(&samples, &descriptions, t.timescale)?;
        let (mut list, clock) = movie.audio_program(id)?;
        for e in &mut list {
            e.duration = rescale(e.duration, clock, scale)?;
        }
        let edits = if list.is_empty() {
            None
        } else {
            Some(SequenceEditList::new(scale, &list, None)?)
        };
        let length = if let Some(edits) = &edits {
            u128::from(edits.duration)
        } else {
            let scaled = u128::from(t.track_duration) * u128::from(scale);
            if scaled % u128::from(movie.timescale) == 0 {
                scaled / u128::from(movie.timescale)
            } else {
                (u128::from(t.duration) * u128::from(scale)).div_ceil(u128::from(t.timescale))
            }
        };
        if !(1..u128::from(u64::MAX)).contains(&length) {
            return Err(Error::Limit);
        }
        Ok(Self {
            stsd,
            samples,
            layout,
            groups,
            timescale: t.timescale,
            duration: t.duration,
            length: length as u64,
            edits,
            bytes,
        })
    }

    pub(crate) fn is_edited(&self) -> bool {
        self.edits.is_some()
    }

    fn set_edits(&mut self, scale: u32, list: &[SequenceEdit]) -> Result<()> {
        let edits = SequenceEditList::new(scale, list, None)?;
        check_segments(list, scale, self.timescale, self.duration)?;
        if edits.duration == u64::MAX {
            return Err(Error::Limit);
        }
        self.length = edits.duration;
        self.edits = Some(edits);
        Ok(())
    }

    fn clip(&mut self, scale: u32, start: u64, duration: u64) -> Result<()> {
        let end = start.checked_add(duration).ok_or(Error::Limit)?;
        if duration == 0 || end > self.length {
            return Err(Error::Invalid("audio clip range"));
        }
        let whole = [SequenceEdit {
            duration: self.length,
            media_time: Some(0),
            rate: NORMAL,
        }];
        let source = self.edits.as_ref().map_or(&whole[..], |e| &e.entries);
        let mut pos = 0;
        let mut clipped = Vec::new();
        for e in source {
            let next = pos + e.duration;
            let lo = start.max(pos);
            let hi = end.min(next);
            if hi > lo {
                let media_time = match e.media_time {
                    None => None,
                    Some(t) => Some(
                        t.checked_add(rescale(lo - pos, scale, self.timescale)?)
                            .ok_or(Error::Limit)?,
                    ),
                };
                clipped.push(SequenceEdit {
                    duration: hi - lo,
                    media_time,
                    rate: NORMAL,
                });
            }
            pos = next;
        }
        self.set_edits(scale, &clipped)
    }

    pub(crate) fn sample_count(&self) -> usize {
        self.samples.len()
    }

    pub(crate) fn append(self, mux: &mut SequenceMuxer) -> Result<u32> {
        let id = mux.next(1)?;
        let (data, _) = mux.data.as_mut().ok_or(Error::Missing("visual track"))?;
        let start = data.0.len();
        let mut header = mux::track_header(id, self.length, 0, 0, 256);
        if let Some(list) = &self.edits {
            list.write(&mut header, 0, false)?;
        }
        let bound = 512
            + self.stsd.len()
            + header.0.len()
            + self
                .groups
                .as_ref()
                .map_or(0, |g| 16 + g.descriptions.len() + g.runs.len())
            + self.layout.table_bytes(self.samples.len());
        if start
            .checked_add(self.bytes)
            .and_then(|v| v.checked_add(bound))
            .is_none_or(|v| v > u32::MAX as usize)
        {
            return Err(Error::Limit);
        }
        let mut media = Writer(Vec::new());
        media.0.try_reserve_exact(bound).map_err(|_| Error::Limit)?;
        let close = mux::media_header(&mut media, b"soun", self.timescale, self.duration);
        media.leaf(b"stsd", self.stsd);
        data.0.try_reserve(self.bytes).map_err(|_| Error::Limit)?;
        let stco = self.layout.write(&mut media, data, &self.samples);
        if let Some(groups) = self.groups {
            media.leaf(b"sgpd", groups.descriptions);
            media.leaf(b"sbgp", groups.runs);
        }
        for end in close {
            media.end(end);
        }
        mux.tracks.push(mux::Track {
            close,
            stco,
            annotations: None,
            is_depth: false,
            calibration_for: None,
            length: self.length,
            header,
            media,
            refs: Vec::new(),
        });
        Ok(id)
    }
}

fn validate_packets(
    packets: &Packets<'_>,
    entries: &[AudioDescription<'_>],
    timescale: u32,
) -> Result<(usize, u64, Layout)> {
    if packets.len() > super::MAX_SAMPLES {
        return Err(Error::Limit);
    }
    if packets.len() == 0 || timescale == 0 {
        return Err(Error::Invalid("audio track timing"));
    }
    let mut previous: Option<AudioSample<'_>> = None;
    let mut layout = Layout::default();
    let mut bytes = 0usize;
    let mut duration = 0u64;
    for s in packets.iter() {
        if s.bytes.len() > MAX_PACKET {
            return Err(Error::Limit);
        }
        if s.duration == 0 || s.bytes.is_empty() {
            return Err(Error::Invalid("empty audio packet or duration"));
        }
        let entry = s
            .description_index
            .checked_sub(1)
            .and_then(|i| entries.get(i as usize))
            .ok_or(Error::Invalid("audio description index"))?;
        if previous.is_none_or(|last| last.description_index != s.description_index) && !s.is_sync {
            return Err(Error::Invalid("dependent audio description switch"));
        }
        layout.observe(previous, s);
        previous = Some(s);
        entry.check_packet(timescale, s.duration, s.bytes.len())?;
        bytes = bytes.checked_add(s.bytes.len()).ok_or(Error::Limit)?;
        duration += u64::from(s.duration);
    }
    Ok((bytes, duration, layout))
}

impl SequenceMuxer {
    /// Append a local `soun` track. Pass one or more audio descriptions
    /// and packets, in decode order, starting each description run at a
    /// sync packet. Use after a visual group, or start an audio-only movie
    /// with [Self::metadata_only]. No transcoding or resampling is performed.
    pub fn add_audio_track(
        &mut self,
        timescale: u32,
        descriptions: &[AudioDescription<'_>],
        samples: &[AudioSample<'_>],
    ) -> Result<u32> {
        self.add_audio_track_with_edits(timescale, descriptions, samples, &[])
    }

    /// Write a local audio track with optional normal-speed trims and gaps.
    /// Edit durations use the movie clock. Start offsets use the audio
    /// clock and may include encoder delay. Empty edits play all packets.
    pub fn add_audio_track_with_edits(
        &mut self,
        timescale: u32,
        descriptions: &[AudioDescription<'_>],
        samples: &[AudioSample<'_>],
        edits: &[SequenceEdit],
    ) -> Result<u32> {
        let stsd = description::encode(descriptions)?;
        let samples = Packets::Input(samples);
        let (bytes, duration, layout) = validate_packets(&samples, descriptions, timescale)?;
        let mut audio = AudioPlan {
            stsd: &stsd,
            samples,
            layout,
            groups: None,
            timescale,
            duration,
            length: self.movie_ticks(duration, timescale)?,
            edits: None,
            bytes,
        };
        if !edits.is_empty() {
            audio.set_edits(self.scale, edits)?;
        }
        audio.append(self)
    }

    /// Copy a self-contained version-zero audio track once, with its
    /// original clock, descriptions, roll recovery and normal-rate edits.
    /// Playback repetitions of other tracks do not loop audio.
    pub fn copy_audio_track(&mut self, movie: &SequenceMovie<'_>, id: u32) -> Result<u32> {
        AudioPlan::new(movie, id, self.scale)?.append(self)
    }

    /// Copy a window of the *edited* audio presentation. Both parameters
    /// use this muxer's movie clock. Existing priming is applied exactly once.
    /// Use a clock representing all source edits and media offsets exactly.
    /// All compressed data, including material outside the window, remains.
    pub fn copy_audio_clip(
        &mut self,
        movie: &SequenceMovie<'_>,
        id: u32,
        start: u64,
        duration: u64,
    ) -> Result<u32> {
        let mut audio = AudioPlan::new(movie, id, self.scale)?;
        audio.clip(self.scale, start, duration)?;
        audio.append(self)
    }

    /// Replace the edit list using absolute media offsets, e.g. an encoder's
    /// reported initial delay, and durations on this muxer's movie clock.
    /// Only normal speed and gaps are supported. The full bitstream remains.
    pub fn copy_audio_track_with_edits(
        &mut self,
        movie: &SequenceMovie<'_>,
        id: u32,
        edits: &[SequenceEdit],
    ) -> Result<u32> {
        let mut audio = AudioPlan::new(movie, id, self.scale)?;
        audio.set_edits(self.scale, edits)?;
        audio.append(self)
    }
}
