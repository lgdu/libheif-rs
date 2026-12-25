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
/// ticks. None is a gap. Rate is nonnegative signed 16.16 (65536 = normal, 0 = dwell).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SequenceEdit {
    pub duration: u64,
    pub media_time: Option<u64>,
    pub rate: u32,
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
    fn time(&self, t: u64) -> u64 {
        t.saturating_sub(self.start)
            .saturating_mul(self.step)
            .min(self.len)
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
fn include(scale: &mut u32, numerator: u64, denominator: u64) -> Result<()> {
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
    fn append(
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
            u64::from(self.scale / media_scale) * u64::from(UNIT) / u64::from(edit.rate)
        };
        let first = composition.partition(samples, |s| s.pts + u64::from(s.duration) <= start);
        let output_end = if step == 0 {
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
                let s = samples[composition.physical(rank)];
                if run.time(s.pts + u64::from(s.duration)) - run.time(s.pts) > u64::from(u32::MAX) {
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
    /// Exact ticks per second for edited frames and presentation seeks.
    /// A multiple of the original media scale, also representing partial\n    /// movie segments and one media tick at each nonzero playback rate.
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
        let rank = run.first + index - run.first_frame;
        let sample_index = self.composition.physical(rank);
        let s = self.samples[sample_index];
        let pts = run.pts + run.time(s.pts);
        let end = if run.step == 0 {
            run.len
        } else {
            run.time(s.pts + u64::from(s.duration))
        };
        let last = run.output_end.min(run.first + count - run.first_frame) - 1;
        Some(SequenceFrameTiming {
            sample_index,
            sample_end: self.composition.input_end(last),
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
        let sample = self.sample_at_pts(run.start + offset.checked_div(run.step).unwrap_or(0))?;
        Some(run.first_frame + (self.composition.rank(sample) - run.first))
    }
}

pub(super) fn playback(
    trak: &[u8],
    length: u64,
    movie_scale: u32,
    scale: u32,
    duration: u64,
    samples: &[SequenceSample<'_>],
    composition: &Composition,
) -> Result<(SequencePlays, Presentation)> {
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
    for _ in 0..count {
        let segment = ticks(&mut r, v)?;
        let time = ticks(&mut r, v)?;
        let time = if v == 0 {
            i64::from(time as i32)
        } else {
            time as i64
        };
        let rate = r.uint(4)? as u32;
        if segment == 0 || time < -1 {
            return Err(Error::Invalid("edit range"));
        }
        if rate > i32::MAX as u32 {
            return Err(Error::Unsupported("reverse edit rate"));
        }
        let media_time = if time == -1 {
            None
        } else {
            Some(
                time.checked_sub(composition.origin)
                    .and_then(|n| u64::try_from(n).ok())
                    .filter(|&n| n < duration)
                    .ok_or(Error::Invalid("edit outside media"))?,
            )
        };
        total = total.checked_add(segment).ok_or(Error::Limit)?;
        edits.push(SequenceEdit {
            duration: segment,
            media_time,
            rate,
        });
    }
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
            include(&mut timeline.scale, e.duration, u64::from(movie_scale))?;
            if e.media_time.is_some() && e.rate != 0 {
                include(
                    &mut timeline.scale,
                    u64::from(UNIT),
                    u64::from(scale) * u64::from(e.rate),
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
        e.duration = if rounded {
            duration
        } else {
            convert(e.duration)?
        };
        let mut gap = 0;
        if let Some(start) = e.media_time {
            if e.rate != 0 {
                let step = u64::from(timeline.scale / scale) * u64::from(UNIT) / u64::from(e.rate);
                let available = (duration - start).saturating_mul(step);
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
