// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{
    Av1Entry, AvifTrack, Error, HeicTrack, HevcEntry, MAX_SAMPLES, Reader, Result, SequenceConfig,
    SequenceDescriptions, SequenceEdit, SequenceEditList, SequenceMuxer, SequencePlays,
    SequenceTrackKind, SequenceWriter, VisualHandler, VisualTrack, packets,
};

use super::{SequenceMovie, write::AudioPlan};

/// Packet-preserving export of one visual group with its Alpha, depth,
/// fixed depth calibration and independent MPEG-4 audio. No stills,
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
    /// Requires forward presentation and fixed dimensions.
    /// Self-contained all-key groups are stored in display order. Other
    /// declared sync samples must also pass AV1 header checks to be reused
    /// as restart points. This checks framing, not full decoder validity.
    pub fn export_for_player(&self, options: PlayerExportOptions) -> Result<PlayerExport> {
        export(self, options)
    }
}

impl HeicTrack<'_> {
    /// Expand the selected group with Alpha, depth and audio into a single-pass HEIC.
    /// Requires forward playback and fixed dimensions. B pictures stay in decode order.
    /// Only declared IDRs can restart a run. A CRA may need leading pictures.
    pub fn export_for_player(&self, options: PlayerExportOptions) -> Result<PlayerExport> {
        export(self, options)
    }
}

trait PlayerEntry<'a> {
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
    configs: Vec<SequenceConfig<'a>>,
    indices: Vec<u32>,
}

impl<'a> Track<'a> {
    fn new<E: PlayerEntry<'a>>(t: &VisualTrack<'a, E>) -> Result<Self> {
        if t.composition.preroll != 0
            || t.descriptions
                .iter()
                .any(|d| (d.width, d.height) != (t.width, t.height) || d.color != t.color)
        {
            return Err(Error::Unsupported(
                "non-output prefix or changing player layout",
            ));
        }
        let mut sync = Vec::with_capacity(t.samples.len());
        for (i, s) in t.samples.iter().enumerate() {
            let entry = t.sample_entry(i).unwrap();
            if matches!(entry.config(), SequenceConfig::Avif(_)) && s.bytes.first() == Some(&0x22) {
                return Err(Error::Unsupported("split AV1 player sample"));
            }
            let restart = s.is_sync && entry.restart(s.bytes);
            if !restart && i > 0 && t.samples[i - 1].description_index != s.description_index {
                return Err(Error::Unsupported("dependent player description switch"));
            }
            sync.push(restart);
        }
        Ok(Self {
            sync,
            configs: t.descriptions.iter().map(|d| d.entry.config()).collect(),
            indices: Vec::new(),
        })
    }

    fn descriptions(&self) -> SequenceDescriptions<'_> {
        SequenceDescriptions {
            configs: &self.configs,
            indices: &self.indices,
        }
    }
}

#[derive(Default)]
struct Plan {
    // Source decode index and duration at the corresponding display rank.
    // Each span is a complete permutation for *every* visual track. Bound it
    // before copying media so large repeat counts cannot amplify allocation.
    samples: Vec<(usize, u32)>,
    // Independent AV1 samples may be copied directly in presentation order.
    display_order: bool,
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

    fn packet<E>(&self, tr: &VisualTrack<'_, E>, i: usize) -> usize {
        if self.display_order {
            tr.composition.physical(i)
        } else {
            i
        }
    }

    fn push<E>(&mut self, t: &VisualTrack<'_, E>, i: usize, dt: u32, limit: usize) -> Result<()> {
        if self.samples.len() >= MAX_SAMPLES {
            return Err(Error::Limit);
        }
        for tr in tracks(t) {
            let i = self.packet(tr, i);
            self.bytes = self
                .bytes
                .checked_add(tr.samples[i].bytes.len())
                .filter(|&n| n <= limit && n < u32::MAX as usize)
                .ok_or(Error::Limit)?;
        }
        self.samples.push((i, dt));
        self.media += u64::from(dt);
        Ok(())
    }

    fn hidden<E>(
        &mut self,
        t: &VisualTrack<'_, E>,
        span: std::ops::Range<usize>,
        options: PlayerExportOptions,
    ) -> Result<()> {
        if !span.is_empty() && !options.allow_edits {
            return Err(Error::Unsupported("player dependencies require edits"));
        }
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
            self.push(t, rank, dt, options.max_media_bytes)?;
        }
        Ok(())
    }

    // A cut ending on a B picture can require a later reference. Take the
    // smallest closed prefix of every permutation, including auxiliary ones.
    // Each iteration either ends or adds at least one physical sample.
    fn close<E>(
        &mut self,
        t: &VisualTrack<'_, E>,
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
            self.hidden(t, end..needed, options)?;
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
    ) -> Result<Self> {
        // FFmpeg and some image readers expose AV1 packets in storage
        // order. Remove this ambiguity only if *every* track is all-intra,
        // with one decoder configuration and no dependent access units.
        let display_order = tracks(t).any(|tr| tr.has_composition_offsets())
            && tracks(t).zip(tables).all(|(tr, table)| {
                matches!(&table.configs[..], [SequenceConfig::Avif(_)])
                    && table.sync.iter().all(|&key| key)
                    && tr.samples.iter().all(|s| self_contained_av1(s.bytes))
            });
        let sync = if display_order {
            Vec::new()
        } else {
            sync_points(t, tables)
        };
        let mut plan = Self {
            display_order,
            bytes: other_bytes,
            ..Self::default()
        };
        for pass in 0..u64::from(plays) {
            let mut end = 0;
            let mut next = None;
            for j in 0..t.pass_frame_count(pass) {
                if t.frame_is_reverse(j) {
                    return Err(Error::Unsupported("reverse player export"));
                }
                let frame = t
                    .pass_frame_timing(pass, j)
                    .ok_or(Error::Invalid("player frame"))?;
                let i = t.composition.rank(frame.sample_index);
                plan.segment(frame.pts - end, None)?;
                if !display_order && next != Some(i) {
                    if let Some(last) = next {
                        plan.close(t, last, options)?;
                    }
                    let pos = sync.partition_point(|&point| point <= i);
                    let start = *sync[..pos]
                        .last()
                        .ok_or(Error::Unsupported("no shared player sync"))?;
                    plan.hidden(t, start..i, options)?;
                }
                plan.segment(u64::from(frame.duration), Some(plan.media))?;
                plan.push(t, i, frame.duration, options.max_media_bytes)?;
                plan.frames += 1;
                end = frame.pts + u64::from(frame.duration);
                next = (!display_order).then_some(i + 1);
            }
            if let Some(last) = next {
                plan.close(t, last, options)?;
            }
            plan.segment(t.pass_duration(pass) - end, None)?;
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
    for (pos, &(i, _)) in plan.samples.iter().enumerate() {
        for (tr, table) in tracks(t).zip(&mut *tables) {
            let packet = plan.packet(tr, i);
            let rank = tr.composition.rank(packet);
            let display = (pos + rank)
                .checked_sub(i)
                .filter(|&d| plan.samples.get(d).is_some_and(|s| s.0 == rank))
                .ok_or(Error::Invalid("player display permutation"))?;
            let sample = tr.samples[packet];
            match tr.kind {
                SequenceTrackKind::Picture => writer.push_sample_at(
                    sample.bytes,
                    plan.samples[display].1,
                    table.sync[packet],
                    display,
                )?,
                SequenceTrackKind::Alpha { .. } => {
                    writer.push_alpha_at(sample.bytes, table.sync[packet], display)?
                }
                SequenceTrackKind::Depth { .. } => {
                    writer.push_depth_at(sample.bytes, table.sync[packet], display)?
                }
            }
            table.indices.push(sample.description_index);
        }
    }
    Ok(())
}

fn export<'a, E: PlayerEntry<'a>>(
    t: &VisualTrack<'a, E>,
    options: PlayerExportOptions,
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
    let mut tables = tracks(t).map(Track::new).collect::<Result<Vec<_>>>()?;
    let scale = t.presentation_timescale();
    // Represent all edit boundaries without rounding the visual clock.
    let mut movie_scale = scale;
    let mut audio = Vec::new();
    let mut calibration = None;
    let mut other_bytes = 0usize;
    if !t.audio_ids.is_empty() || t.depth_track().is_some() {
        let movie = SequenceMovie::parse(t.source_file)?;
        if let Some(depth) = t.depth_track() {
            calibration = movie.depth_calibration(depth.id)?;
            if let Some(c) = &calibration {
                other_bytes = c.to_sample()?.len();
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
    let mut plan = Plan::build(t, plays, &tables, options, other_bytes)?;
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
    let mut desc = tables.iter().map(Track::descriptions);
    let pictures = desc.next().unwrap();
    let alpha = t.alpha_track().and_then(|_| desc.next());
    let depth = desc.next();
    let id = writer.finish_into(&mut mux, options.handler, pictures, alpha, depth)?;
    for a in audio {
        a.append(&mut mux)?;
    }
    if let Some(c) = calibration {
        mux.add_depth_calibration(id + 1 + u32::from(alpha.is_some()), &c)?;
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
