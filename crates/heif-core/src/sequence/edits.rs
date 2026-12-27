// SPDX-License-Identifier: LGPL-3.0-or-later
use super::composition::Composition;
use super::{
    Error, MAX_SAMPLES, Reader, Result, SequencePlays, SequenceSample, VisualTrack, optional,
    required, ticks,
};

/// One displayed frame, in [VisualTrack::presentation_timescale] ticks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SequenceFrameTiming {
    /// Index in [VisualTrack::samples]. Edits may select a sample more than once.
    pub sample_index: usize,
    /// Exclusive input limit including references required by reordered pictures.
    pub sample_end: usize,
    pub pts: u64,
    pub duration: u32,
}

/// A movie edit. Duration uses movie ticks, media_time uses normalized media
/// ticks. None is a gap. Rate holds the raw signed 16.16 bits (65536 = normal,
/// 0 = dwell). Reverse edits start at the exclusive upper media boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SequenceEdit {
    pub duration: u64,
    pub media_time: Option<u64>,
    pub rate: u32,
}

impl SequenceEdit {
    /// Play backwards from `media_end`, using a positive 16.16 speed magnitude.
    pub fn reverse(duration: u64, media_end: u64, speed: u32) -> Result<Self> {
        if duration == 0 || media_end == 0 || !(1..=1 << 31).contains(&speed) {
            return Err(Error::Invalid("reverse edit"));
        }
        Ok(Self {
            duration,
            media_time: Some(media_end),
            rate: speed.wrapping_neg(),
        })
    }

    pub fn signed_rate(&self) -> i32 {
        self.rate as i32
    }
}

const UNIT: u32 = 65536;

#[derive(Debug)]
struct Run {
    pts: u64,
    len: u64,
    start: u64,
    rate: u32,
    // Exact presentation ticks per media tick, zero for a held picture.
    step: u64,
    first: usize,
    output_end: usize,
    first_frame: usize,
}

impl Run {
    fn reverse(&self) -> bool {
        (self.rate as i32) < 0
    }
    fn frame_bounds(&self, s: SequenceSample<'_>) -> (u64, u64) {
        let end = s.pts + u64::from(s.duration);
        if self.reverse() {
            (self.time(end), self.time(s.pts))
        } else if self.step == 0 {
            (0, self.len)
        } else {
            (self.time(s.pts), self.time(end))
        }
    }

    fn time(&self, t: u64) -> u64 {
        let distance = if self.reverse() {
            self.start.saturating_sub(t)
        } else {
            t.saturating_sub(self.start)
        };
        distance.saturating_mul(self.step).min(self.len)
    }
}

#[derive(Debug, Default)]
pub(super) struct Presentation {
    runs: Vec<Run>,
    scale: u32,
    duration: u64,
    frames: usize,
    // Zero unless a final pass ends partway through the edit list.
    tail: u64,
    tail_frames: usize,
}

// Include a denominator in the presentation clock without rounding or
// modifying the physical media clock. Cap the public scale at u32::MAX.
pub(super) fn include(scale: &mut u32, numerator: u64, denominator: u64) -> Result<()> {
    let mut a = denominator;
    let mut b = ((u128::from(numerator) * u128::from(*scale)) % u128::from(a)) as u64;
    while b != 0 {
        (a, b) = (b, a % b);
    }
    *scale = u32::try_from(
        u64::from(*scale)
            .checked_mul(denominator / a)
            .ok_or(Error::Limit)?,
    )
    .map_err(|_| Error::Limit)?;
    Ok(())
}

impl Presentation {
    pub(super) fn plain(
        scale: u32,
        duration: u64,
        samples: &[SequenceSample<'_>],
        map: &Composition,
    ) -> Result<Self> {
        let mut p = Self {
            scale,
            ..Self::default()
        };
        p.append(
            samples,
            map,
            SequenceEdit {
                duration,
                media_time: Some(0),
                rate: UNIT,
            },
            scale,
        )?;
        Ok(p)
    }
    pub(super) fn append(
        &mut self,
        samples: &[SequenceSample<'_>],
        composition: &Composition,
        edit: SequenceEdit,
        media_scale: u32,
    ) -> Result<()> {
        let pts = self.duration;
        let len = edit.duration;
        self.duration = pts.checked_add(len).ok_or(Error::Limit)?;
        let Some(start) = edit.media_time else {
            return Ok(());
        };
        let step = if edit.rate == 0 {
            0
        } else {
            u64::from(self.scale / media_scale) * u64::from(UNIT)
                / u64::from(edit.signed_rate().unsigned_abs())
        };
        let reverse = edit.signed_rate() < 0;
        let low = if reverse {
            start
                .checked_sub(len.div_ceil(step))
                .ok_or(Error::Invalid("reverse edit outside media"))?
        } else {
            start
        };
        let first = composition.partition(samples, |s| s.pts + u64::from(s.duration) <= low);
        let output_end = if reverse {
            composition.partition(samples, |s| s.pts < start)
        } else if step == 0 {
            first + 1
        } else {
            let end = start.checked_add(len.div_ceil(step)).ok_or(Error::Limit)?;
            composition.partition(samples, |s| s.pts < end)
        };
        let first_frame = self.frames;
        self.frames = self
            .frames
            .checked_add(output_end - first)
            .filter(|&n| n <= MAX_SAMPLES)
            .ok_or(Error::Limit)?;
        let run = Run {
            pts,
            len,
            start,
            rate: edit.rate,
            step,
            first,
            output_end,
            first_frame,
        };
        if step != 1 && len > u64::from(u32::MAX) {
            // No truncation of the existing u32 frame duration API.
            if step == 0 {
                return Err(Error::Limit);
            }
            for rank in first..output_end {
                let s = samples[composition.physical(composition.slot(rank))];
                let (a, b) = run.frame_bounds(s);
                if b - a > u64::from(u32::MAX) {
                    return Err(Error::Limit);
                }
            }
        }
        self.runs.push(run);
        Ok(())
    }

    pub(super) fn aligned(&self, scale: u32, other: &Self, other_scale: u32) -> bool {
        let same = |x: u64, y: u64| {
            u128::from(x) * u128::from(other.scale) == u128::from(y) * u128::from(self.scale)
        };
        same(self.duration, other.duration)
            && same(self.tail, other.tail)
            && self.runs.len() == other.runs.len()
            && self.runs.iter().zip(&other.runs).all(|(a, b)| {
                same(a.pts, b.pts)
                    && same(a.len, b.len)
                    && a.rate == b.rate
                    && u128::from(a.start) * u128::from(other_scale)
                        == u128::from(b.start) * u128::from(scale)
            })
    }
}

impl<E> VisualTrack<'_, E> {
    /// Play the complete media timeline once. Keep composition order and
    /// non-output markers. Original file and track header durations remain
    /// available for inspection.
    pub fn without_edits(mut self) -> Result<Self> {
        self.plays = super::SequencePlays::Finite(1);
        self.presentation = super::edits::Presentation::plain(
            self.timescale,
            self.duration,
            &self.samples,
            &self.composition,
        )?;
        for aux in [&mut self.alpha, &mut self.depth, &mut self.thumbnail] {
            if let Some(track) = aux.take() {
                *aux = Some(Box::new(track.without_edits()?));
            }
        }
        Ok(self)
    }

    /// Exact ticks per second for edited frames and presentation seeks.
    /// A multiple of the original media scale, also representing partial
    /// movie segments and one media tick at each nonzero playback rate.
    pub fn presentation_timescale(&self) -> u32 {
        self.presentation.scale
    }

    /// Duration of one edited pass, including gaps, in presentation ticks.
    pub fn presentation_duration(&self) -> u64 {
        self.presentation.duration
    }

    /// Displayed frames in a complete pass.
    pub fn frame_count(&self) -> usize {
        self.presentation.frames
    }

    /// Duration of a partial final pass, if present, in presentation ticks.
    pub fn tail_duration(&self) -> Option<u64> {
        (self.presentation.tail != 0).then_some(self.presentation.tail)
    }

    /// Duration of one zero-based pass, or zero outside the declared passes.
    pub fn pass_duration(&self, pass: u64) -> u64 {
        if let SequencePlays::Finite(n) = self.plays {
            if pass >= n {
                return 0;
            }
            if pass + 1 == n && self.presentation.tail != 0 {
                return self.presentation.tail;
            }
        }
        self.presentation.duration
    }

    /// Frame count of a zero-based pass, including a possibly clipped last pass.
    pub fn pass_frame_count(&self, pass: u64) -> usize {
        match self.pass_duration(pass) {
            0 => 0,
            d if d == self.presentation.duration => self.frame_count(),
            _ => self.presentation.tail_frames,
        }
    }

    /// True when this displayed frame belongs to a negative-rate edit.
    pub fn frame_is_reverse(&self, index: usize) -> bool {
        let runs = &self.presentation.runs;
        index < self.frame_count()
            && runs[runs.partition_point(|r| r.first_frame <= index) - 1].reverse()
    }

    /// Whether the decoder must drain and reset after this display frame.
    pub fn frame_ends_edit(&self, index: usize) -> bool {
        index < self.frame_count()
            && (index + 1 == self.frame_count()
                || self
                    .presentation
                    .runs
                    .binary_search_by_key(&(index + 1), |r| r.first_frame)
                    .is_ok())
    }

    /// Project a pass-local display index onto the original media samples.
    pub fn frame_timing(&self, index: usize) -> Option<SequenceFrameTiming> {
        self.pass_frame_timing(0, index)
    }

    /// Pass-local timing with the final frame and decoder read-ahead clipped.
    pub fn pass_frame_timing(&self, pass: u64, index: usize) -> Option<SequenceFrameTiming> {
        let count = self.pass_frame_count(pass);
        if index >= count {
            return None;
        }
        let runs = &self.presentation.runs;
        let run = &runs[runs.partition_point(|r| r.first_frame <= index) - 1];
        let offset = index - run.first_frame;
        let rank = if run.reverse() {
            run.output_end - 1 - offset
        } else {
            run.first + offset
        };
        let sample_index = self.composition.physical(self.composition.slot(rank));
        let s = self.samples[sample_index];
        let (begin, end) = run.frame_bounds(s);
        let pts = run.pts + begin;
        let last = if run.reverse() {
            rank
        } else {
            run.output_end.min(run.first + count - run.first_frame) - 1
        };
        Some(SequenceFrameTiming {
            sample_index,
            sample_end: self.composition.input_end(self.composition.slot(last)),
            pts,
            duration: ((run.pts + end).min(self.pass_duration(pass)) - pts) as u32,
        })
    }

    /// Locate a pass-local tick. Gaps and the exclusive end return None.
    pub fn frame_at_pts(&self, pts: u64) -> Option<usize> {
        self.pass_frame_at_pts(0, pts)
    }

    /// Locate a pass-local tick, respecting the last pass's exclusive end.
    pub fn pass_frame_at_pts(&self, pass: u64, pts: u64) -> Option<usize> {
        if pts >= self.pass_duration(pass) {
            return None;
        }
        let runs = &self.presentation.runs;
        let run = &runs[runs.partition_point(|r| r.pts <= pts).checked_sub(1)?];
        let offset = pts - run.pts;
        if offset >= run.len {
            return None;
        }
        let tick = offset.checked_div(run.step).unwrap_or(0);
        let media = if run.reverse() {
            run.start.checked_sub(tick + 1)?
        } else {
            run.start + tick
        };
        let rank = self
            .composition
            .display_index(self.composition.rank(self.sample_at_pts(media)?));
        Some(
            run.first_frame
                + if run.reverse() {
                    run.output_end - 1 - rank
                } else {
                    rank - run.first
                },
        )
    }
}

pub(super) fn read_list(
    edts: &[u8],
    origin: i64,
    track: &super::SequenceTrack<'_>,
    fragment_clock: Option<u32>,
) -> Result<(Vec<SequenceEdit>, u64, usize, bool)> {
    let duration = track.duration;
    let mut r = Reader(required(edts, b"elst")?);
    let (v, repeat) = r.full(1, 1)?;
    let count = r.uint(4)?;
    if count > 1024 {
        return Err(Error::Limit);
    }
    if count == 0 || r.0.len() != count * if v == 1 { 20 } else { 12 } {
        return Err(Error::Invalid("edit count"));
    }
    let mut edits = Vec::with_capacity(count);
    let mut total = 0u64;
    let mut open = false;
    for i in 0..count {
        let mut segment = ticks(&mut r, v)?;
        let time = ticks(&mut r, v)?;
        let time = if v == 0 {
            i64::from(time as i32)
        } else {
            time as i64
        };
        let rate = r.uint(4)? as u32;
        if time < -1 {
            return Err(Error::Invalid("edit range"));
        }
        let media_time = if time == -1 {
            None
        } else {
            Some(
                time.checked_sub(origin)
                    .and_then(|n| u64::try_from(n).ok())
                    .filter(|&n| {
                        if (rate as i32) < 0 {
                            n > 0 && n <= duration
                        } else {
                            n < duration
                        }
                    })
                    .ok_or(Error::Invalid("edit outside media"))?,
            )
        };
        // FFmpeg leaves the last edit open in both populated and delayed
        // moov layouts. Video starts at the earliest composition timestamp.
        // Audio may skip encoder priming on its own media clock.
        if segment == 0 {
            let clock = fragment_clock.ok_or(Error::Invalid("edit range"))?;
            let start = media_time.ok_or(Error::Invalid("edit range"))?;
            if i + 1 != count
                || repeat != 0
                || rate != UNIT
                || (start != 0 && &track.handler != b"soun")
                || edits
                    .iter()
                    .any(|e: &SequenceEdit| e.media_time.is_some() || e.rate != UNIT)
            {
                return Err(Error::Invalid("edit range"));
            }
            segment = track.movie_ticks(duration - start, clock)?;
            open = true;
        }
        total = total.checked_add(segment).ok_or(Error::Limit)?;
        edits.push(SequenceEdit {
            duration: segment,
            media_time,
            rate,
        });
    }
    Ok((edits, total, repeat, open))
}

pub(super) fn playback(
    track: &super::SequenceTrack<'_>,
    movie_scale: u32,
    samples: &[SequenceSample<'_>],
    composition: &Composition,
) -> Result<(SequencePlays, Presentation)> {
    let (trak, length, scale, duration) = (
        track.trak,
        track.track_duration,
        track.timescale,
        track.duration,
    );
    let movie = u128::from(movie_scale);
    let media = u128::from(scale);
    let whole =
        |segment: u64| (u128::from(duration) * movie).abs_diff(u128::from(segment) * media) < media;
    let mut timeline = Presentation {
        scale,
        ..Default::default()
    };
    let Some(edts) = optional(trak, b"edts")? else {
        if composition.preroll != 0 {
            return Err(Error::Invalid("non-output samples without edit"));
        }
        if length == u64::MAX || !whole(length) {
            return Err(Error::Invalid("track duration"));
        }
        timeline.append(
            samples,
            composition,
            SequenceEdit {
                duration,
                media_time: Some(0),
                rate: UNIT,
            },
            scale,
        )?;
        return Ok((SequencePlays::Finite(1), timeline));
    };
    let (edits, total, repeat, open) = read_list(
        edts,
        composition.origin,
        track,
        track.open_edit.then_some(movie_scale),
    )?;
    let count = edits.len();
    let (plays, tail) = if repeat == 1 && length == u64::MAX {
        (SequencePlays::Infinite, 0)
    } else if length == u64::MAX || (repeat == 0 && length != total) {
        return Err(Error::Invalid("edit list duration"));
    } else {
        (
            SequencePlays::Finite(length.div_ceil(total)),
            length % total,
        )
    };

    // Preserve the existing full-media convention for movie-clock rounding
    // (e.g. Chimera). A partial repetition must retain the movie clock.
    let rounded = count == 1
        && tail == 0
        && edits[0].media_time == Some(0)
        && edits[0].rate == UNIT
        && whole(total);
    if !rounded {
        for e in &edits {
            // The open segment ends exactly on a media tick. Its rounded
            // header duration must not inflate the presentation clock.
            if !open || e.media_time.is_none() {
                include(&mut timeline.scale, e.duration, u64::from(movie_scale))?;
            }
            if e.media_time.is_some() && e.rate != 0 {
                include(
                    &mut timeline.scale,
                    u64::from(UNIT),
                    u64::from(scale) * u64::from(e.signed_rate().unsigned_abs()),
                )?;
            }
        }
        include(&mut timeline.scale, tail, u64::from(movie_scale))?;
    }
    let convert = move |d: u64| {
        u64::try_from(u128::from(d) * u128::from(timeline.scale) / movie).map_err(|_| Error::Limit)
    };
    let tail = convert(tail)?;
    for mut e in edits {
        e.duration = if open && e.media_time.is_some() {
            duration
                .checked_mul(u64::from(timeline.scale / scale))
                .ok_or(Error::Limit)?
        } else if rounded {
            duration
        } else {
            convert(e.duration)?
        };
        let mut gap = 0;
        if let Some(start) = e.media_time {
            if e.rate != 0 {
                let step = u64::from(timeline.scale / scale) * u64::from(UNIT)
                    / u64::from(e.signed_rate().unsigned_abs());
                let span = if e.signed_rate() < 0 {
                    start
                } else {
                    duration - start
                };
                let available = span.saturating_mul(step);
                if e.duration > available {
                    // Nokia C041 has a decode-only prefix and a trailing gap.
                    if e.rate != UNIT
                        || start != 0
                        || count != 1
                        || repeat != 0
                        || (composition.preroll == 0 && !whole(total))
                    {
                        return Err(Error::Invalid("edit outside media"));
                    }
                    gap = e.duration - available;
                    e.duration = available;
                }
            }
        }
        timeline.append(samples, composition, e, scale)?;
        timeline.duration = timeline.duration.checked_add(gap).ok_or(Error::Limit)?;
    }
    if timeline.frames == 0 {
        return Err(Error::Invalid("no visible edits"));
    }
    if tail != 0 {
        timeline.tail = tail;
        for run in &timeline.runs {
            if tail <= run.pts {
                break;
            }
            if run.reverse() {
                let t = run.start - (tail - run.pts).min(run.len).div_ceil(run.step);
                timeline.tail_frames += run.output_end
                    - composition.partition(samples, |s| s.pts + u64::from(s.duration) <= t);
                continue;
            }
            let end = if run.step == 0 {
                run.output_end
            } else {
                let t = run.start + (tail - run.pts).min(run.len).div_ceil(run.step);
                composition.partition(samples, |s| s.pts < t)
            };
            timeline.tail_frames += end - run.first;
        }
        if length < total {
            // No full pass exists. Expose the actually visible prefix as pass 0.
            if timeline.tail_frames == 0 {
                return Err(Error::Invalid("no visible edits"));
            }
            timeline.frames = timeline.tail_frames;
            timeline.duration = tail;
        }
    }
    Ok((plays, timeline))
}
