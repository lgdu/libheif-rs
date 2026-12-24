// SPDX-License-Identifier: LGPL-3.0-or-later
use crate::{DecodeError, Format, MAX_PIXELS, PlanarImage, hevc, native};
use heif_core::{HeicTrack, SequenceFrameTiming, SequencePlays};
use std::iter::FusedIterator;

mod seek;
pub use seek::SequenceCursor;

/// One displayed HEIC frame. All planes are owned and retain their coded
/// bit depth. Timestamps and durations use the picture track's media clock.
#[derive(Debug)]
pub struct SequenceFrame {
    /// Zero-based playback pass. PTS is cumulative across passes.
    pub play_index: u32,
    /// Display position in this pass after applying edits.
    pub index: usize,
    /// Original sample number, independent of the presentation timeline.
    pub sample_index: usize,
    pub pts: u64,
    pub duration: u32,
    pub image: PlanarImage,
    /// Native monochrome opacity. No range expansion is applied.
    pub alpha: Option<PlanarImage>,
    /// Synchronized depth samples, independent of opacity.
    pub depth: Option<PlanarImage>,
}

/// Sequential playback of a non-fragmented `hvc1` HEIC animation.
/// Each visual track has its own libde265 context. Frame references are
/// retained until the end of an edit. An error terminates playback.
/// This entry point never substitutes the still primary for a frame.
///
/// ```no_run
/// # fn example(bytes: &[u8]) -> Result<(), heif_heic::DecodeError> {
/// let decoder = heif_heic::SequenceDecoder::new(bytes)?;
/// let timescale = decoder.track().timescale;
/// for frame in decoder {
///     let f = frame?;
///     println!("frame {} at {}/{} s", f.index, f.pts, timescale);
/// }
/// # Ok(()) }
/// ```
pub struct SequenceDecoder<'a> {
    track: HeicTrack<'a>,
    color: Stream,
    alpha: Option<Stream>,
    depth: Option<Stream>,
    passes: u32,
    play: u32,
    next: usize,
}

impl<'a> SequenceDecoder<'a> {
    /// Decode one edited pass with a single worker.
    pub fn new(bytes: &'a [u8]) -> Result<Self, DecodeError> {
        Self::with_threads(bytes, 1)
    }

    /// Decode one edited pass with 1 to 64 color workers.
    pub fn with_threads(bytes: &'a [u8], threads: u32) -> Result<Self, DecodeError> {
        Self::with_playback(bytes, threads, 1)
    }

    /// Honor the declared repetitions up to `max_plays`, including the first
    /// pass. A non-repeating track still plays only once.
    pub fn with_playback(
        bytes: &'a [u8],
        threads: u32,
        max_plays: u32,
    ) -> Result<Self, DecodeError> {
        if !(1..=64).contains(&threads) {
            return Err(DecodeError::Invalid("thread count"));
        }
        if max_plays == 0 {
            return Err(DecodeError::Invalid("playback limit"));
        }
        let track = HeicTrack::parse(bytes).map_err(DecodeError::Container)?;
        let passes = match track.plays {
            SequencePlays::Finite(n) => n.min(u64::from(max_plays)) as u32,
            SequencePlays::Infinite => max_plays,
        };
        track
            .presentation_duration()
            .checked_mul(u64::from(passes))
            .ok_or(DecodeError::Limit)?;
        let color = Stream::new(&track, threads)?;
        let alpha = track.alpha_track().map(|t| Stream::new(t, 1)).transpose()?;
        let depth = track.depth_track().map(|t| Stream::new(t, 1)).transpose()?;
        Ok(Self {
            track,
            color,
            alpha,
            depth,
            passes,
            play: 0,
            next: 0,
        })
    }

    /// The physical sample table, edit index, and movie and media clocks.
    pub fn track(&self) -> &HeicTrack<'a> {
        &self.track
    }

    /// Displayed frames in one pass.
    pub fn frame_count(&self) -> usize {
        self.track.frame_count()
    }

    /// Duration of one pass in picture media ticks, including gaps.
    pub fn duration(&self) -> u64 {
        self.track.presentation_duration()
    }

    // Commit the next position only after all required tracks delivered.
    // A failed decode leaves the iterator at EOF until another explicit seek.
    fn advance(
        &mut self,
        index: usize,
        timing: SequenceFrameTiming,
        start: usize,
    ) -> Result<SequenceFrame, DecodeError> {
        let count = self.frame_count();
        self.next = count;
        let frame = self.decode(index, timing, start)?;
        if index + 1 == count && self.play + 1 < self.passes {
            self.play += 1;
            self.next = 0;
        } else {
            self.next = index + 1;
        }
        Ok(frame)
    }

    fn decode(
        &mut self,
        index: usize,
        timing: SequenceFrameTiming,
        start: usize,
    ) -> Result<SequenceFrame, DecodeError> {
        let image = self.color.decode(&self.track, timing, start)?;
        let alpha = self
            .alpha
            .as_mut()
            .zip(self.track.alpha_track())
            .map(|(stream, t)| stream.decode(t, timing, start))
            .transpose()?;
        let depth = self
            .depth
            .as_mut()
            .zip(self.track.depth_track())
            .map(|(stream, t)| stream.decode(t, timing, start))
            .transpose()?;
        Ok(SequenceFrame {
            index,
            play_index: self.play,
            sample_index: timing.sample_index,
            pts: self.duration() * u64::from(self.play) + timing.pts,
            duration: timing.duration,
            image,
            alpha,
            depth,
        })
    }
}

impl Iterator for SequenceDecoder<'_> {
    type Item = Result<SequenceFrame, DecodeError>;

    fn next(&mut self) -> Option<Self::Item> {
        let index = self.next;
        let timing = self.track.frame_timing(index)?;
        Some(self.advance(index, timing, 0))
    }
}

impl FusedIterator for SequenceDecoder<'_> {}

struct Stream {
    format: Format,
    threads: u32,
    decoder: Option<native::Decoder<'static>>,
    next_input: usize,
}

impl Stream {
    fn new(track: &HeicTrack<'_>, threads: u32) -> Result<Self, DecodeError> {
        if track
            .width
            .checked_mul(track.height)
            .ok_or(DecodeError::Limit)?
            > MAX_PIXELS
        {
            return Err(DecodeError::Limit);
        }
        Ok(Self {
            format: hevc::track_format(track)?,
            threads,
            decoder: None,
            next_input: 0,
        })
    }

    fn decode(
        &mut self,
        track: &HeicTrack<'_>,
        timing: SequenceFrameTiming,
        start: usize,
    ) -> Result<PlanarImage, DecodeError> {
        let SequenceFrameTiming {
            sample_index,
            sample_end,
            ..
        } = timing;
        if self.decoder.is_none() {
            let mut decoder = native::Decoder::new(self.threads, None)?;
            for nal in track.config_nals() {
                decoder.push(nal)?;
            }
            self.decoder = Some(decoder);
            self.next_input = start;
            // Sequential edits reconstruct from sample zero. A seek has
            // already verified a common restart for all visual dependencies.
            for i in start..sample_index {
                self.read(track, i, sample_end, |_| Ok(()))?;
            }
        }
        let frame = self.read(track, sample_index, sample_end, |pic| {
            Ok(pic.render(true)?.into_planar())
        })?;
        if sample_index + 1 == sample_end {
            let mut finished = self.decoder.take().expect("active HEVC decoder");
            finished.check_end()?;
        }
        Ok(frame)
    }

    fn read<T>(
        &mut self,
        track: &HeicTrack<'_>,
        index: usize,
        end: usize,
        consume: fn(&native::Borrowed<'_, '_>) -> Result<T, DecodeError>,
    ) -> Result<T, DecodeError> {
        let decoder = self.decoder.as_mut().expect("active HEVC decoder");
        // Pull before submitting more data. libde265 may delay output until
        // a subsequent sample, including the final flush. Never cross a cut.
        loop {
            if let Some(output) = decoder.receive(track, index, self.format, consume)? {
                return Ok(output);
            }
            if self.next_input == end {
                return Err(DecodeError::Invalid("missing HEVC output picture"));
            }
            // Even the largest single-layer HEVC DPB holds at most 16
            // pictures. Allow a further input window for decoder latency.
            if self.next_input >= index + 32 {
                return Err(DecodeError::Limit);
            }
            let n = self.next_input;
            hevc::submit_sample(
                track.samples()[n].bytes,
                track.nal_length_size,
                n == 0,
                |nal| decoder.push_at(nal, n as i64 + 1),
            )?;
            self.next_input += 1;
            if self.next_input == end {
                decoder.flush()?;
            }
        }
    }
}
