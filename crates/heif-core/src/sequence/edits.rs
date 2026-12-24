// SPDX-License-Identifier: LGPL-3.0-or-later
use super::composition::Composition;
use super::{
    Error, MAX_SAMPLES, Reader, Result, SequencePlays, SequenceSample, VisualTrack, optional,
    required, ticks,
};

/// One displayed frame in a single presentation, in picture media ticks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SequenceFrameTiming {
    /// Index in [VisualTrack::samples]. Edits may select a sample more than once.
    pub sample_index: usize,
    /// Exclusive sample limit for decoder read-ahead in this edit.
    pub sample_end: usize,
    pub pts: u64,
    pub duration: u32,
}

// Keep just the non-empty runs. Even a long loop or overlapping cuts never
// duplicate the sample table. Gaps are represented by the next run's PTS.
#[derive(Debug)]
struct Run {
    pts: u64,
    start: u64,
    end: u64,
    first: usize,
    output_end: usize,
    first_frame: usize,
}

#[derive(Debug, Default)]
pub(super) struct Presentation {
    runs: Vec<Run>,
    duration: u64,
    frames: usize,
}

impl Presentation {
    fn append(
        &mut self,
        samples: &[SequenceSample<'_>],
        composition: &Composition,
        start: Option<u64>,
        len: u64,
    ) -> Result<()> {
        let pts = self.duration;
        self.duration = pts.checked_add(len).ok_or(Error::Limit)?;
        let Some(start) = start else {
            return Ok(());
        };
        let end = start.checked_add(len).ok_or(Error::Limit)?;
        let first = composition.partition(samples, |s| s.pts + u64::from(s.duration) <= start);
        let output_end = composition.partition(samples, |s| s.pts < end);
        let first_frame = self.frames;
        self.frames = first_frame
            .checked_add(output_end - first)
            .filter(|&n| n <= MAX_SAMPLES)
            .ok_or(Error::Limit)?;
        self.runs.push(Run {
            pts,
            start,
            end,
            first,
            output_end,
            first_frame,
        });
        Ok(())
    }

    pub(super) fn aligned(&self, scale: u32, other: &Self, other_scale: u32) -> bool {
        let same = |x: u64, y: u64| {
            u128::from(x) * u128::from(other_scale) == u128::from(y) * u128::from(scale)
        };
        same(self.duration, other.duration)
            && self.runs.len() == other.runs.len()
            && self
                .runs
                .iter()
                .zip(&other.runs)
                .all(|(a, b)| same(a.pts, b.pts) && same(a.start, b.start) && same(a.end, b.end))
    }
}

impl<E> VisualTrack<'_, E> {
    /// Duration of one edited pass, including gaps, in media ticks.
    pub fn presentation_duration(&self) -> u64 {
        self.presentation.duration
    }

    /// Number of displayed frames in one edited pass.
    pub fn frame_count(&self) -> usize {
        self.presentation.frames
    }

    /// Whether the decoder must drain and reset after this display frame.
    /// This cannot be inferred from the physical sample number with B pictures.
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
    /// A cut through a sample clips its timing without changing its pixels.
    pub fn frame_timing(&self, index: usize) -> Option<SequenceFrameTiming> {
        if index >= self.frame_count() {
            return None;
        }
        let runs = &self.presentation.runs;
        let run = &runs[runs.partition_point(|r| r.first_frame <= index) - 1];
        let rank = run.first + (index - run.first_frame);
        let sample_index = self.composition.physical(rank);
        let s = self.samples[sample_index];
        let start = s.pts.max(run.start);
        let end = (s.pts + u64::from(s.duration)).min(run.end);
        Some(SequenceFrameTiming {
            sample_index,
            sample_end: self.composition.input_end(run.output_end - 1),
            pts: run.pts + (start - run.start),
            duration: (end - start) as u32, // bounded by the original sample
        })
    }

    /// Pass-local frame containing a presentation tick. Gaps, the exclusive
    /// end and ticks outside the presentation return `None`.
    pub fn frame_at_pts(&self, pts: u64) -> Option<usize> {
        let runs = &self.presentation.runs;
        let run = &runs[runs.partition_point(|r| r.pts <= pts).checked_sub(1)?];
        let offset = pts - run.pts;
        if offset >= run.end - run.start {
            return None;
        }
        let sample = self.sample_at_pts(run.start + offset)?;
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
    let whole = |segment: u64| {
        // A complete media pass can be rounded to the movie clock (e.g. Chimera).
        (u128::from(duration) * movie).abs_diff(u128::from(segment) * media) < media
    };
    let mut timeline = Presentation::default();
    let Some(edts) = optional(trak, b"edts")? else {
        if composition.preroll != 0 {
            return Err(Error::Invalid("non-output samples without edit"));
        }
        if length == u64::MAX || !whole(length) {
            return Err(Error::Invalid("track duration"));
        }
        timeline.append(samples, composition, Some(0), duration)?;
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
    let mut total = 0u64;
    for _ in 0..count {
        let segment = ticks(&mut r, v)?;
        let time = ticks(&mut r, v)?;
        let time = if v == 0 {
            i64::from(time as i32)
        } else {
            time as i64
        };
        if segment == 0 || time < -1 {
            return Err(Error::Invalid("edit range"));
        }
        if r.uint(4)? != 65536 {
            return Err(Error::Unsupported("edit rate"));
        }
        total = total.checked_add(segment).ok_or(Error::Limit)?;
        let scaled = u128::from(segment) * media;
        let len = if count == 1 && time >= 0 && time == composition.origin && whole(segment) {
            duration
        } else if scaled % movie == 0 {
            u64::try_from(scaled / movie).map_err(|_| Error::Limit)?
        } else {
            return Err(Error::Unsupported("fractional media tick in edit"));
        };
        if time == -1 {
            timeline.append(samples, composition, None, len)?;
            continue;
        }
        let start = time
            .checked_sub(composition.origin)
            .and_then(|t| u64::try_from(t).ok())
            .filter(|&s| s < duration)
            .ok_or(Error::Invalid("edit outside media"))?;
        if len > duration - start {
            // Nokia C041 describes a single full presentation with a
            // decode-only prefix and a longer movie clock. Preserve its
            // trailing gap without extending or repeating the final frame.
            if composition.preroll == 0 || count != 1 || start != 0 || repeat != 0 {
                return Err(Error::Invalid("edit outside media"));
            }
            timeline.append(samples, composition, Some(start), duration)?;
            timeline.append(samples, composition, None, len - duration)?;
        } else {
            timeline.append(samples, composition, Some(start), len)?;
        }
    }
    if timeline.frames == 0 {
        return Err(Error::Invalid("no visible edits"));
    }
    let plays = if repeat == 1 && length == u64::MAX {
        SequencePlays::Infinite
    } else if length == u64::MAX || length % total != 0 || (repeat == 0 && length != total) {
        return Err(Error::Unsupported("partial sequence repetition"));
    } else {
        SequencePlays::Finite(length / total)
    };
    Ok((plays, timeline))
}
