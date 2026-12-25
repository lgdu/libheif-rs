// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{
    Av1Entry, AvifTrack, Error, HeicTrack, HevcEntry, MAX_SAMPLES, Reader, Result, SequenceConfig,
    SequenceDescriptions, SequenceEdit, SequenceEditList, SequenceMuxer, SequencePlays,
    SequenceTrackKind, SequenceWriter, VisualHandler, VisualTrack, packets,
};

/// Packet-preserving export of one visual group. No stills, audio, other
/// visual groups or timed metadata are copied. Alpha keeps its own samples.
#[derive(Clone, Copy, Debug)]
pub struct PlayerExportOptions {
    /// Picture for image readers or Video for video demuxers. Some video
    /// players present only the color track even when Alpha is present.
    pub handler: VisualHandler,
    /// Maximum number of passes including the first. By default expand all
    /// finite passes and reject infinite playback. A cap never adds passes.
    pub max_plays: Option<u32>,
    /// Permit non-repeating edits for empty time and hidden decoder input.
    /// Players that ignore edits can expose that input or skip a gap.
    /// The default rejects any output that needs these edits.
    pub allow_edits: bool,
    /// Limit on compressed payload, including Alpha, repeats and preroll.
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
    /// Additional physical samples per track needed for decoding.
    pub preroll: usize,
    /// Number of non-repeating edit entries, including empty intervals.
    pub edits: usize,
    /// Compressed payload bytes across all exported tracks.
    pub media_bytes: usize,
}

impl AvifTrack<'_> {
    /// Expand the selected animation and its Alpha into a single-pass AVIF.
    /// Requires forward presentation in decode order and fixed dimensions.
    /// Declared sync samples must also pass AV1 header checks to be reused
    /// as restart points. This checks framing, not full decoder validity.
    pub fn export_for_player(&self, options: PlayerExportOptions) -> Result<PlayerExport> {
        export(self, options)
    }
}

impl HeicTrack<'_> {
    /// Expand the selected animation and its Alpha into a single-pass HEIC.
    /// Requires forward presentation in decode order and fixed dimensions.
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

// Cache each sample's own restart decision once. A track can have additional
// valid sync points between the common ones used for cutting.
struct Track<'a> {
    sync: Vec<bool>,
    configs: Vec<SequenceConfig<'a>>,
    indices: Vec<u32>,
}

impl<'a> Track<'a> {
    fn new<E: PlayerEntry<'a>>(t: &VisualTrack<'a, E>) -> Result<Self> {
        if t.has_composition_offsets()
            || t.descriptions
                .iter()
                .any(|d| (d.width, d.height) != (t.width, t.height) || d.color != t.color)
        {
            return Err(Error::Unsupported("reordered or changing player layout"));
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
    // Physical source sample and output delta. Build and bound the schedule
    // before copying media so large repeat counts cannot amplify allocation.
    samples: Vec<(usize, u32)>,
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

    fn push<E>(&mut self, t: &VisualTrack<'_, E>, i: usize, dt: u32, limit: usize) -> Result<()> {
        if self.samples.len() >= MAX_SAMPLES {
            return Err(Error::Limit);
        }
        let alpha = t.alpha_track().map_or(0, |a| a.samples[i].bytes.len());
        self.bytes = self
            .bytes
            .checked_add(t.samples[i].bytes.len() + alpha)
            .filter(|&n| n <= limit && n < u32::MAX as usize)
            .ok_or(Error::Limit)?;
        self.samples.push((i, dt));
        self.media += u64::from(dt);
        Ok(())
    }

    fn build<E>(
        t: &VisualTrack<'_, E>,
        plays: u32,
        color: &Track<'_>,
        alpha: Option<&Track<'_>>,
        options: PlayerExportOptions,
    ) -> Result<Self> {
        let mut plan = Self::default();
        let mut sync = Vec::new();
        for (i, &key) in color.sync.iter().enumerate() {
            if key && alpha.is_none_or(|a| a.sync[i]) {
                sync.push(i);
            }
        }
        let factor = t
            .presentation_timescale()
            .checked_div(t.timescale)
            .filter(|&n| n != 0)
            .ok_or(Error::Invalid("player media clock"))?;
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
                let i = frame.sample_index;
                plan.segment(frame.pts - end, None)?;
                if next != Some(i) {
                    let pos = sync.partition_point(|&point| point <= i);
                    let start = *sync[..pos]
                        .last()
                        .ok_or(Error::Unsupported("no shared player sync"))?;
                    if start != i && !options.allow_edits {
                        return Err(Error::Unsupported("player preroll requires edits"));
                    }
                    for k in start..i {
                        let dt = t.samples[k]
                            .decode_duration
                            .checked_mul(factor)
                            .ok_or(Error::Limit)?;
                        plan.push(t, k, dt, options.max_media_bytes)?;
                    }
                }
                plan.segment(u64::from(frame.duration), Some(plan.media))?;
                plan.push(t, i, frame.duration, options.max_media_bytes)?;
                plan.frames += 1;
                end = frame.pts + u64::from(frame.duration);
                next = Some(i + 1);
            }
            plan.segment(t.pass_duration(pass) - end, None)?;
        }
        if plan.edits.len() == 1 && plan.edits[0].media_time == Some(0) {
            plan.edits.clear();
        }
        if !plan.edits.is_empty() && !options.allow_edits {
            return Err(Error::Unsupported("player gaps require edits"));
        }
        Ok(plan)
    }
}

fn export<'a, E: PlayerEntry<'a>>(
    t: &VisualTrack<'a, E>,
    options: PlayerExportOptions,
) -> Result<PlayerExport> {
    if t.kind != SequenceTrackKind::Picture
        || t.depth_track().is_some()
        || !t.audio_track_ids().is_empty()
    {
        return Err(Error::Unsupported(
            "player export requires picture and optional Alpha",
        ));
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
    let mut color = Track::new(t)?;
    let mut alpha = t.alpha_track().map(Track::new).transpose()?;
    let plan = Plan::build(t, plays, &color, alpha.as_ref(), options)?;
    let scale = t.presentation_timescale();
    let mut writer = SequenceWriter::with_optional_color(
        t.width.try_into().map_err(|_| Error::Limit)?,
        t.height.try_into().map_err(|_| Error::Limit)?,
        scale,
        SequencePlays::Finite(1),
        t.color,
    )?;
    if !plan.edits.is_empty() {
        writer.set_edits(SequenceEditList::new(scale, &plan.edits, None)?);
    }
    writer.set_premultiplied(t.is_premultiplied());
    for &(i, dt) in &plan.samples {
        let s = t.samples[i];
        writer.push_sample(s.bytes, dt, color.sync[i])?;
        color.indices.push(s.description_index);
        if let (Some(aux), Some(a)) = (t.alpha_track(), &mut alpha) {
            let s = aux.samples[i];
            writer.push_alpha(s.bytes, a.sync[i])?;
            a.indices.push(s.description_index);
        }
    }
    let mut mux = SequenceMuxer::new(scale)?;
    writer.finish_into(
        &mut mux,
        options.handler,
        color.descriptions(),
        alpha.as_ref().map(Track::descriptions),
        None,
    )?;
    Ok(PlayerExport {
        bytes: mux.finish()?,
        plays,
        frames: plan.frames,
        preroll: plan.samples.len() - plan.frames,
        edits: plan.edits.len(),
        media_bytes: plan.bytes,
    })
}
