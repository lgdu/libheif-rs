// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{
    Av1Entry, AvifTrack, Error, HeicTrack, HevcEntry, MAX_SAMPLES, Reader, Result, SequenceConfig,
    SequenceDescriptions, SequenceEdit, SequenceEditList, SequenceMuxer, SequencePlays,
    SequenceTrackKind, SequenceWriter, VisualHandler, VisualTrack, packets,
};

use super::{SampleEntry, SequenceMovie, write::AudioPlan};
mod hevc;

/// Packet-preserving export of one visual group with its Alpha, depth,
/// static or timed depth calibration and independent MPEG-4 audio. No stills,
/// other visual groups or unrelated timed metadata are copied.
#[derive(Clone, Copy, Debug)]
pub struct PlayerExportOptions {
    /// Picture for image readers or Video for video demuxers. Some video
    /// players present only the color track even when Alpha is present.
    pub handler: VisualHandler,
    /// Maximum number of passes including the first. By default expand all
    /// finite passes and reject infinite playback. A cap never adds passes.
    pub max_plays: Option<u32>,
    /// Permit non-repeating edits for empty time, hidden decoder input
    /// and trimmed audio (including encoder delay). All audio packets remain.
    /// Players that ignore edits can expose that input or skip a gap.
    /// The default rejects any output that needs these edits.
    pub allow_edits: bool,
    /// Limit on compressed payload, including auxiliary media, audio and repeats.
    /// This does not include box overhead. Default is 256 MiB.
    pub max_media_bytes: usize,
}

impl Default for PlayerExportOptions {
    fn default() -> Self {
        Self {
            handler: VisualHandler::Picture,
            max_plays: None,
            allow_edits: false,
            max_media_bytes: 256 << 20,
        }
    }
}

/// Expanded, single-pass movie and its physical storage costs.
#[derive(Debug)]
pub struct PlayerExport {
    pub bytes: Vec<u8>,
    /// Number of source passes materialized, including any partial tail.
    pub plays: u32,
    /// Visible frames in the edited output timeline.
    pub frames: usize,
    /// Extra visual samples per track, including future B-frame references.
    pub preroll: usize,
    /// Number of non-repeating edit entries, including empty intervals.
    pub edits: usize,
    /// Payload bytes across all exported tracks, including depth calibration.
    pub media_bytes: usize,
}

impl AvifTrack<'_> {
    /// Expand the selected group with Alpha, depth and audio into a single-pass AVIF.
    /// Requires stable color. Each reversed frame must be a self-contained
    /// key frame on every selected visual track.
    /// Unambiguous split tile groups are joined without re-encoding.
    /// Self-contained all-key groups are stored in display order. Other
    /// declared sync samples must also pass AV1 header checks to be reused
    /// as restart points. This checks framing, not full decoder validity.
    pub fn export_for_player(&self, options: PlayerExportOptions) -> Result<PlayerExport> {
        export(self, options, None, false)
    }

    /// Fill otherwise empty display intervals with a caller-selected frame.
    /// `sample` is a zero-based physical color sample index in this track,
    /// before applying edits. Its aligned Alpha/depth images are included.
    /// The application chooses the content (e.g. a transparent slate).
    /// All selected packets must be independently decodable. A dependent
    /// frame after a gap may still require decoder preroll and allow_edits.
    /// The returned frame count and byte budget include every inserted packet.
    pub fn export_for_player_with_gap_frame(
        &self,
        options: PlayerExportOptions,
        sample: usize,
    ) -> Result<PlayerExport> {
        export(self, options, Some(sample), false)
    }
}

impl HeicTrack<'_> {
    /// Write a single hev1 video description and repeat VPS/SPS/PPS at
    /// each independent IDR. Useful when fragment readers ignore changes
    /// to tfhd.sample_description_index. The primary video may change size,
    /// but not NAL length width, profile, chroma or depth. Auxiliary tracks
    /// retain their own descriptions. Added bytes count against max_media_bytes.
    pub fn export_for_player_in_band(&self, options: PlayerExportOptions) -> Result<PlayerExport> {
        if options.handler != VisualHandler::Video {
            return Err(Error::Unsupported("hev1 requires a video handler"));
        }
        export(self, options, None, true)
    }

    /// Expand the selected group with Alpha, depth and audio into a single-pass HEIC.
    /// Requires stable color. Reverse edits can select independent IDRs
    /// on all visual tracks. Forward B pictures and decode-only samples
    /// stay in decode order.
    /// Only declared IDRs can restart a run. A CRA may need leading pictures.
    pub fn export_for_player(&self, options: PlayerExportOptions) -> Result<PlayerExport> {
        export(self, options, None, false)
    }

    /// Fill otherwise empty display intervals with a caller-selected frame.
    /// `sample` is a zero-based physical color sample index in this track,
    /// before applying edits. Its aligned Alpha/depth images are included.
    /// The application chooses the content (e.g. a transparent slate).
    /// All selected packets must be independently decodable. A dependent
    /// frame after a gap may still require decoder preroll and allow_edits.
    /// The returned frame count and byte budget include every inserted packet.
    pub fn export_for_player_with_gap_frame(
        &self,
        options: PlayerExportOptions,
        sample: usize,
    ) -> Result<PlayerExport> {
        export(self, options, Some(sample), false)
    }
}

pub(super) trait PlayerEntry<'a>: SampleEntry<'a> {
    fn config(&self) -> SequenceConfig<'a>;
    fn restart(&self, bytes: &[u8]) -> bool;
}

impl<'a> PlayerEntry<'a> for HevcEntry<'a> {
    fn config(&self) -> SequenceConfig<'a> {
        SequenceConfig::Heic(self.hevc_config)
    }
    fn restart(&self, bytes: &[u8]) -> bool {
        let mut r = Reader(bytes);
        let mut picture = None;
        while !r.0.is_empty() {
            let Ok(nal) = r.uint(self.nal_length_size).and_then(|n| r.take(n)) else {
                return false;
            };
            if nal.len() < 3 || nal[0] & 0x81 != 0 || !(1..=7).contains(&nal[1]) {
                return false;
            }
            let kind = nal[0] >> 1;
            if kind <= 31 {
                let first = nal[2] & 0x80 != 0;
                if !matches!(kind, 19 | 20)
                    || first != picture.is_none()
                    || picture.is_some_and(|k| k != kind)
                {
                    return false;
                }
                picture = Some(kind);
            }
        }
        picture.is_some()
    }
}

impl<'a> PlayerEntry<'a> for Av1Entry<'a> {
    fn config(&self) -> SequenceConfig<'a> {
        SequenceConfig::Avif(self.av1_config)
    }
    fn restart(&self, bytes: &[u8]) -> bool {
        // A sequence header may be delivered via av1C or in the sample.
        // A normal uncompressed header starts with show_existing_frame,
        // frame_type and show_frame. Never restart on a frame reference.
        let mut reduced = None;
        for data in [&self.av1_config[4..], bytes] {
            let mut r = Reader(data);
            while !r.0.is_empty() {
                let start = r.0;
                let Ok((kind, n)) = packets::obu(&mut r) else {
                    return false;
                };
                let payload = &start[start.len() - r.0.len() - n..];
                match kind {
                    1 if n > 0 => reduced = Some(payload[0] & 8 != 0),
                    2 | 5 | 15 => {}
                    3 | 6 if n > 0 => {
                        return reduced.is_some_and(|still| still || payload[0] >> 4 == 1);
                    }
                    _ => return false,
                }
            }
        }
        false
    }
}

// Changing storage order is stricter than starting the decoder. Accept only
// one complete AV1 frame with its own sequence header, no hidden second unit
// and no continuation tiles. The restart check separately verifies a key frame.
fn self_contained_av1(bytes: &[u8]) -> bool {
    let mut r = Reader(bytes);
    let (mut header, mut frame) = (false, false);
    while !r.0.is_empty() {
        let Ok((kind, n)) = packets::obu(&mut r) else {
            return false;
        };
        match kind {
            1 if n > 0 && !header && !frame => header = true,
            6 if n > 0 && header && !frame => frame = true,
            2 if !header && !frame => {}
            15 => {}
            _ => return false,
        }
    }
    frame
}

// Cache each sample's own restart decision once. A track can have additional
// valid sync points between the common ones used for cutting.
struct Track<'a> {
    sync: Vec<bool>,
    // Bytes carried from the preceding packet. No table on normal tracks.
    carry: Vec<u32>,
    placement: hevc::Placement,
    configs: Vec<SequenceConfig<'a>>,
    indices: Vec<u32>,
}

impl<'a> Track<'a> {
    fn new<E: PlayerEntry<'a>>(t: &VisualTrack<'a, E>, inline: bool) -> Result<Self> {
        let mut configs = Vec::with_capacity(t.descriptions.len());
        for d in &t.descriptions {
            if d.color != t.color {
                return Err(Error::Unsupported("changing player color"));
            }
            let config = d.entry.config();
            configs.push(if (d.width, d.height) == (t.width, t.height) {
                config
            } else {
                config.with_dimensions(
                    d.width.try_into().map_err(|_| Error::Limit)?,
                    d.height.try_into().map_err(|_| Error::Limit)?,
                )
            });
        }
        let mut sync = Vec::with_capacity(t.samples.len());
        let mut lengths = Vec::new();
        let mut prefix: &'a [u8] = &[];
        for (i, s) in t.samples.iter().enumerate() {
            let entry = t.sample_entry(i).unwrap();
            let mut payload = s.bytes;
            let mut carry = &[][..];
            if matches!(entry.config(), SequenceConfig::Avif(_)) {
                if prefix.is_empty() && matches!(s.bytes.first(), Some(0x22 | 0x26)) {
                    return Err(Error::Unsupported("orphan AV1 continuation"));
                }
                if let Some(next) = t
                    .samples
                    .get(i + 1)
                    .filter(|n| n.description_index == s.description_index)
                {
                    (payload, carry) = s.bytes.split_at(packets::boundary(s.bytes, next.bytes)?);
                }
            }
            if prefix.len() > super::MAX_PACKET - payload.len() {
                return Err(Error::Limit);
            }
            let restart = s.is_sync && prefix.is_empty() && entry.restart(payload);
            if !carry.is_empty() {
                if lengths.is_empty() {
                    lengths
                        .try_reserve_exact(t.samples.len())
                        .map_err(|_| Error::Limit)?;
                    lengths.resize(t.samples.len(), 0);
                }
                lengths[i + 1] = carry.len() as u32;
            }
            prefix = carry;
            if !restart && i > 0 && t.config_index(i - 1) != t.config_index(i) {
                return Err(Error::Unsupported("dependent player description switch"));
            }
            sync.push(restart);
        }
        Ok(Self {
            placement: hevc::Placement::prepare(t, &sync, inline)?,
            sync,
            configs,
            carry: lengths,
            indices: Vec::new(),
        })
    }

    fn fragments<E>(&self, t: &VisualTrack<'a, E>, i: usize) -> (&'a [u8], &[u8], &'a [u8]) {
        if let Some(parts) = self.placement.split(t, i, self.sync[i]) {
            return parts;
        }
        let bytes = t.samples[i].bytes;
        if self.carry.is_empty() {
            return (&[], &[], bytes);
        }
        let prefix = match self.carry[i] {
            0 => &[][..],
            n => {
                let prev = t.samples[i - 1].bytes;
                &prev[prev.len() - n as usize..]
            }
        };
        let next = self.carry.get(i + 1).copied().unwrap_or(0) as usize;
        (prefix, &[], &bytes[..bytes.len() - next])
    }

    fn packet<E>(&self, t: &VisualTrack<'a, E>, i: usize) -> Result<std::borrow::Cow<'a, [u8]>> {
        let (prefix, insert, payload) = self.fragments(t, i);
        if prefix.is_empty() && insert.is_empty() {
            return Ok(std::borrow::Cow::Borrowed(payload));
        }
        let mut unit = Vec::new();
        unit.try_reserve_exact(prefix.len() + insert.len() + payload.len())
            .map_err(|_| Error::Limit)?;
        unit.extend_from_slice(prefix);
        unit.extend_from_slice(insert);
        unit.extend_from_slice(payload);
        Ok(std::borrow::Cow::Owned(unit))
    }

    fn descriptions(&self) -> SequenceDescriptions<'_> {
        SequenceDescriptions {
            configs: &self.configs,
            indices: &self.indices,
        }
    }
}

// A forward run retains the input decode permutation. A reversed edit
// materializes only independent packets in presentation order. Never apply
// the color track's permutation to an independently reordered auxiliary.
#[derive(Clone, Copy)]
struct Slot {
    index: usize,
    duration: u32,
    direct: bool,
}

impl Slot {
    fn packet<E>(self, tr: &VisualTrack<'_, E>) -> usize {
        if self.direct {
            tr.composition.physical(self.index)
        } else {
            self.index
        }
    }
}

#[derive(Default)]
struct Plan {
    samples: Vec<Slot>,
    edits: Vec<SequenceEdit>,
    bytes: usize,
    frames: usize,
    media: u64,
}

impl Plan {
    fn segment(&mut self, duration: u64, start: Option<u64>) -> Result<()> {
        if duration == 0 {
            return Ok(());
        }
        if let Some(last) = self.edits.last_mut() {
            if last.media_time.map(|t| t + last.duration) == start {
                last.duration = last.duration.checked_add(duration).ok_or(Error::Limit)?;
                return Ok(());
            }
        }
        if self.edits.len() == 1024 {
            return Err(Error::Limit);
        }
        self.edits.push(SequenceEdit {
            duration,
            media_time: start,
            rate: 1 << 16,
        });
        Ok(())
    }

    fn push<E>(
        &mut self,
        t: &VisualTrack<'_, E>,
        tables: &[Track<'_>],
        slot: Slot,
        limit: usize,
    ) -> Result<()> {
        if self.samples.len() >= MAX_SAMPLES {
            return Err(Error::Limit);
        }
        for (tr, table) in tracks(t).zip(tables) {
            let packet = slot.packet(tr);
            let (prefix, insert, payload) = table.fragments(tr, packet);
            if slot.direct {
                let s = tr.samples[packet];
                let av1 = matches!(
                    table.configs[s.description_index as usize - 1],
                    SequenceConfig::Avif(_) | SequenceConfig::AvifSized(..)
                );
                // A sync flag alone cannot make an inter frame independent.
                // HEVC restart() has already checked the IDR NAL units.
                if !table.sync[packet]
                    || s.duration == 0
                    || (av1
                        && (!prefix.is_empty()
                            || payload.len() != s.bytes.len()
                            || !self_contained_av1(payload)))
                {
                    return Err(Error::Unsupported("dependent direct player frame"));
                }
            }
            self.bytes = self
                .bytes
                .checked_add(prefix.len() + insert.len() + payload.len())
                .filter(|&n| n <= limit && n < u32::MAX as usize)
                .ok_or(Error::Limit)?;
        }
        self.samples.push(slot);
        self.media += u64::from(slot.duration);
        Ok(())
    }

    fn gap<E>(
        &mut self,
        t: &VisualTrack<'_, E>,
        tables: &[Track<'_>],
        mut duration: u64,
        fill: Option<usize>,
        options: PlayerExportOptions,
    ) -> Result<()> {
        let Some(index) = fill else {
            return self.segment(duration, None);
        };
        self.segment(duration, Some(self.media))?;
        // A gap may outlast stts.sample_delta. Split it without rounding.
        while duration != 0 {
            let dt = duration.min(u64::from(u32::MAX)) as u32;
            self.push(
                t,
                tables,
                Slot {
                    index,
                    duration: dt,
                    direct: true,
                },
                options.max_media_bytes,
            )?;
            self.frames += 1;
            duration -= u64::from(dt);
        }
        Ok(())
    }

    fn hidden<E>(
        &mut self,
        t: &VisualTrack<'_, E>,
        tables: &[Track<'_>],
        span: std::ops::Range<usize>,
        options: PlayerExportOptions,
    ) -> Result<()> {
        let factor = t
            .presentation_timescale()
            .checked_div(t.timescale)
            .filter(|&n| n != 0)
            .ok_or(Error::Invalid("player media clock"))?;
        for rank in span {
            let dt = t.samples[t.composition.physical(rank)]
                .duration
                .checked_mul(factor)
                .ok_or(Error::Limit)?;
            if !options.allow_edits && (dt != 0 || self.samples.is_empty()) {
                return Err(Error::Unsupported("player dependencies require edits"));
            }
            self.push(
                t,
                tables,
                Slot {
                    index: rank,
                    duration: dt,
                    direct: false,
                },
                options.max_media_bytes,
            )?;
        }
        Ok(())
    }

    // A cut ending on a B picture can require a later reference. Take the
    // smallest closed prefix of every permutation, including auxiliary ones.
    // Each iteration either ends or adds at least one physical sample.
    fn close<E>(
        &mut self,
        t: &VisualTrack<'_, E>,
        tables: &[Track<'_>],
        mut end: usize,
        options: PlayerExportOptions,
    ) -> Result<()> {
        while end > 0 {
            let needed = tracks(t)
                .map(|tr| tr.composition.input_end(end - 1))
                .max()
                .unwrap();
            if needed == end {
                break;
            }
            self.hidden(t, tables, end..needed, options)?;
            end = needed;
        }
        Ok(())
    }

    fn build<E>(
        t: &VisualTrack<'_, E>,
        plays: u32,
        tables: &[Track<'_>],
        options: PlayerExportOptions,
        other_bytes: usize,
        fill: Option<usize>,
    ) -> Result<Self> {
        // FFmpeg and some image readers expose AV1 packets in storage
        // order. Remove this ambiguity only if *every* track is all-intra,
        // with validated configuration changes and no dependent access units.
        let display_order =
            tracks(t).any(|tr| tr.has_composition_offsets())
                && tracks(t).zip(tables).all(|(tr, table)| {
                    table.configs.iter().all(|c| {
                        matches!(c, SequenceConfig::Avif(_) | SequenceConfig::AvifSized(..))
                    }) && table.sync.iter().all(|&key| key)
                        && tr.samples.iter().all(|s| self_contained_av1(s.bytes))
                });
        let sync = if display_order {
            Vec::new()
        } else {
            sync_points(t, tables)
        };
        let mut plan = Self {
            bytes: other_bytes,
            ..Self::default()
        };
        for pass in 0..u64::from(plays) {
            let mut end = 0;
            let mut next = None;
            for j in 0..t.pass_frame_count(pass) {
                let direct = display_order || t.frame_is_reverse(j);
                let frame = t
                    .pass_frame_timing(pass, j)
                    .ok_or(Error::Invalid("player frame"))?;
                let i = t.composition.rank(frame.sample_index);
                let gap = frame.pts - end;
                if gap != 0 && fill.is_some() {
                    if let Some(last) = next.take() {
                        plan.close(t, tables, last, options)?;
                    }
                }
                plan.gap(t, tables, gap, fill, options)?;
                // Decode-only slots between consecutive pictures belong to
                // this run. They consume bytes and DTS, never presentation time.
                if let Some(last) = next {
                    if !direct && last < i && t.samples[last..i].iter().all(|s| s.duration == 0) {
                        plan.hidden(t, tables, last..i, options)?;
                        next = Some(i);
                    }
                }
                if direct {
                    if let Some(last) = next {
                        plan.close(t, tables, last, options)?;
                    }
                } else if next != Some(i) {
                    if let Some(last) = next {
                        plan.close(t, tables, last, options)?;
                    }
                    let pos = sync.partition_point(|&point| point <= i);
                    let start = *sync[..pos]
                        .last()
                        .ok_or(Error::Unsupported("no shared player sync"))?;
                    plan.hidden(t, tables, start..i, options)?;
                }
                plan.segment(u64::from(frame.duration), Some(plan.media))?;
                plan.push(
                    t,
                    tables,
                    Slot {
                        index: i,
                        duration: frame.duration,
                        direct,
                    },
                    options.max_media_bytes,
                )?;
                plan.frames += 1;
                end = frame.pts + u64::from(frame.duration);
                next = (!direct).then_some(i + 1);
            }
            if let Some(last) = next {
                plan.close(t, tables, last, options)?;
            }
            plan.gap(t, tables, t.pass_duration(pass) - end, fill, options)?;
        }
        // Preserve the C041 single overhanging edit. Splitting its trailing
        // gap into a second elst entry makes FFmpeg replay the entire GOP.
        if t.composition.preroll != 0
            && plan.samples.first().is_some_and(|s| s.duration == 0)
            && plan.edits.len() == 2
            && plan.edits[0].media_time == Some(0)
            && plan.edits[0].duration == plan.media
            && plan.edits[1].media_time.is_none()
        {
            plan.edits[0].duration = plan
                .media
                .checked_add(plan.edits[1].duration)
                .ok_or(Error::Limit)?;
            plan.edits.pop();
        }
        // A prefix ending on a B picture can still have hidden references
        // at the end. Removing its only edit would make those frames visible.
        if plan.edits.len() == 1
            && plan.edits[0].media_time == Some(0)
            && plan.edits[0].duration == plan.media
        {
            plan.edits.clear();
        }
        if !plan.edits.is_empty() && !options.allow_edits {
            return Err(Error::Unsupported("player gaps require edits"));
        }
        Ok(plan)
    }
}

fn tracks<'s, 'a, E>(t: &'s VisualTrack<'a, E>) -> impl Iterator<Item = &'s VisualTrack<'a, E>> {
    std::iter::once(t)
        .chain(t.alpha_track())
        .chain(t.depth_track())
}

fn sync_points<E>(t: &VisualTrack<'_, E>, tables: &[Track<'_>]) -> Vec<usize> {
    (0..t.samples.len())
        .filter(|&i| {
            tracks(t).zip(tables).all(|(tr, table)| {
                table.sync[i] && (i == 0 || tr.composition.input_end(i - 1) == i)
            })
        })
        .collect()
}

fn append_tracks<E>(
    t: &VisualTrack<'_, E>,
    tables: &mut [Track<'_>],
    plan: &Plan,
    writer: &mut SequenceWriter,
) -> Result<()> {
    for (pos, &slot) in plan.samples.iter().enumerate() {
        for (tr, table) in tracks(t).zip(&mut *tables) {
            let packet = slot.packet(tr);
            let rank = tr.composition.rank(packet);
            let display = (pos + rank)
                .checked_sub(slot.index)
                .filter(|&d| {
                    plan.samples
                        .get(d)
                        .is_some_and(|s| s.index == rank && s.direct == slot.direct)
                })
                .ok_or(Error::Invalid("player display permutation"))?;
            let sample = tr.samples[packet];
            let bytes = table.packet(tr, packet)?;
            match tr.kind {
                SequenceTrackKind::Picture if sample.duration == 0 => {
                    let factor = t.presentation_timescale() / t.timescale;
                    writer.push_non_output_sample(
                        &bytes,
                        sample
                            .decode_duration
                            .checked_mul(factor)
                            .ok_or(Error::Limit)?,
                        table.sync[packet],
                    )?
                }
                SequenceTrackKind::Picture => writer.push_sample_at(
                    &bytes,
                    plan.samples[display].duration,
                    table.sync[packet],
                    display,
                )?,
                SequenceTrackKind::Alpha { .. } => {
                    writer.push_alpha_at(&bytes, table.sync[packet], display)?
                }
                SequenceTrackKind::Depth { .. } => {
                    writer.push_depth_at(&bytes, table.sync[packet], display)?
                }
            }
            table
                .indices
                .push(tr.config_index(packet).unwrap() as u32 + 1);
        }
    }
    Ok(())
}

fn export<'a, E: PlayerEntry<'a>>(
    t: &VisualTrack<'a, E>,
    options: PlayerExportOptions,
    gap_sample: Option<usize>,
    inline: bool,
) -> Result<PlayerExport> {
    if t.kind != SequenceTrackKind::Picture {
        return Err(Error::Unsupported("player requires a main visual track"));
    }
    let count = match (t.plays, options.max_plays) {
        (_, Some(0)) => return Err(Error::Invalid("zero player pass limit")),
        (SequencePlays::Infinite, None) => {
            return Err(Error::Unsupported("unbounded player export"));
        }
        (SequencePlays::Infinite, Some(n)) => u64::from(n),
        (SequencePlays::Finite(n), cap) => cap.map_or(n, |m| n.min(u64::from(m))),
    };
    if count == 0
        || count > MAX_SAMPLES as u64
        || (count - 1) * t.frame_count() as u64 > MAX_SAMPLES as u64
    {
        return Err(Error::Limit);
    }
    let plays = count as u32;
    let mut tables = tracks(t)
        .enumerate()
        .map(|(i, tr)| Track::new(tr, inline && i == 0))
        .collect::<Result<Vec<_>>>()?;
    let scale = t.presentation_timescale();
    // Represent all edit boundaries without rounding the visual clock.
    let mut movie_scale = scale;
    let mut audio = Vec::new();
    let mut calibration = None;
    let mut other_bytes = 0usize;
    if !t.audio_ids.is_empty() || t.depth_track().is_some() {
        let movie = SequenceMovie::parse(t.source_file)?;
        if let Some(depth) = t.depth_track() {
            calibration = movie.depth_calibration_timeline(depth.id)?;
            if let Some(c) = &mut calibration {
                let end = t
                    .presentation_duration()
                    .checked_mul(count - 1)
                    .and_then(|v| v.checked_add(t.pass_duration(count - 1)))
                    .ok_or(Error::Limit)?;
                other_bytes = c.trim(end, scale)?;
            }
        }
        if !t.audio_ids.is_empty() {
            super::edits::include(&mut movie_scale, 1, u64::from(movie.timescale))?;
            for &id in &t.audio_ids {
                let (_, clock) = movie.audio_program(id)?;
                super::edits::include(&mut movie_scale, 1, u64::from(clock))?;
            }
        }
        let mut audio_samples = 0;
        for &id in &t.audio_ids {
            let a = AudioPlan::new(&movie, id, movie_scale)?;
            if a.is_edited() && !options.allow_edits {
                return Err(Error::Unsupported("audio timing requires edits"));
            }
            audio_samples += a.sample_count();
            if audio_samples > MAX_SAMPLES {
                return Err(Error::Limit);
            }
            other_bytes = other_bytes
                .checked_add(a.bytes)
                .filter(|&n| n <= options.max_media_bytes)
                .ok_or(Error::Limit)?;
            audio.push(a);
        }
    }
    let mut mux = SequenceMuxer::new(movie_scale)?;
    let fill = gap_sample
        .map(|i| {
            let sample = t
                .samples
                .get(i)
                .ok_or(Error::Invalid("player gap sample"))?;
            if sample.duration == 0 {
                return Err(Error::Invalid("decode-only player gap sample"));
            }
            Ok(t.composition.rank(i))
        })
        .transpose()?;
    let mut plan = Plan::build(t, plays, &tables, options, other_bytes, fill)?;
    let mut writer = SequenceWriter::with_optional_color(
        t.width.try_into().map_err(|_| Error::Limit)?,
        t.height.try_into().map_err(|_| Error::Limit)?,
        scale,
        SequencePlays::Finite(1),
        t.color,
    )?;
    if !plan.edits.is_empty() {
        for e in &mut plan.edits {
            e.duration = e
                .duration
                .checked_mul(u64::from(movie_scale / scale))
                .ok_or(Error::Limit)?;
        }
        writer.set_edits(SequenceEditList::new(movie_scale, &plan.edits, None)?);
    }
    writer.set_premultiplied(t.is_premultiplied());
    append_tracks(t, &mut tables, &plan, &mut writer)?;
    writer.in_band_hevc = inline;
    // Rewrite only the primary video. Keep the physical descriptions and
    // sample indices of auxiliary lanes independent of any in-band change.
    let (main, auxiliary) = tables.split_first_mut().unwrap();
    let mut desc = auxiliary.iter().map(Track::descriptions);
    let mut configs = Vec::new();
    if inline {
        configs.push(
            main.placement
                .config(main.configs[t.initial], t.initial, true)?,
        );
        main.indices.fill(1);
    } else if !main.placement.rewrites() {
        configs.extend_from_slice(&main.configs);
    } else {
        let mut remap = vec![0; main.configs.len()];
        for index in &mut main.indices {
            let i = *index as usize - 1;
            if remap[i] == 0 {
                configs.push(main.placement.config(main.configs[i], i, false)?);
                remap[i] = configs.len() as u32;
            }
            *index = remap[i];
        }
    }
    let pictures = SequenceDescriptions {
        configs: &configs,
        indices: &main.indices,
    };
    let alpha = t.alpha_track().and_then(|_| desc.next());
    let depth = desc.next();
    let id = writer.finish_into(&mut mux, options.handler, pictures, alpha, depth)?;
    for a in audio {
        a.append(&mut mux)?;
    }
    if let Some(c) = calibration {
        c.append(&mut mux, id + 1 + u32::from(alpha.is_some()))?;
    }
    Ok(PlayerExport {
        bytes: mux.finish()?,
        plays,
        frames: plan.frames,
        preroll: plan.samples.len() - plan.frames,
        edits: plan.edits.len(),
        media_bytes: plan.bytes,
    })
}
