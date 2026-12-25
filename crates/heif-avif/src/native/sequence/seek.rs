// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{AvifFrameTiming, AvifTrack, DecodeError, SequenceDecoder, SequenceFrame};
use heif_core::ItemError;

/// A seekable animation iterator. Both seek methods return the target
/// picture immediately. The following `next()` reads its successor.
/// An explicit seek can restart playback after EOF or a decode error.
///
/// Frame numbers and timestamps are absolute across the playback passes
/// allowed by [SequenceDecoder::with_playback]. The frame's `index` is
/// still local to its pass.
///
/// ```no_run
/// # fn example(data: &[u8]) -> Result<(), heif_avif::DecodeError> {
/// let mut cursor = heif_avif::SequenceDecoder::new(data)?.into_cursor();
/// let first = cursor.seek_frame(0)?;
/// let again = cursor.seek_timestamp(first.pts + u64::from(first.duration) - 1)?;
/// assert_eq!(again.index, 0);
/// let second = cursor.next().transpose()?;
/// # Ok(()) }
/// ```
pub struct SequenceCursor<'a> {
    decoder: SequenceDecoder<'a>,
    start: Option<usize>,
}

impl<'a> SequenceDecoder<'a> {
    /// Enable random access without reparsing, changing the current position
    /// or allocating another set of decoder contexts.
    pub fn into_cursor(self) -> SequenceCursor<'a> {
        SequenceCursor {
            decoder: self,
            start: None,
        }
    }
}

impl<'a> SequenceCursor<'a> {
    /// Ticks per second for [Self::seek_timestamp] and returned frames.
    pub fn timescale(&self) -> u32 {
        self.decoder.timescale()
    }

    /// The same validated timeline used by sequential playback.
    pub fn track(&self) -> &AvifTrack<'a> {
        self.decoder.track()
    }

    /// Actual pass-local restart sample of the last successful seek.
    /// A valid target that fails decoding clears this value.
    pub fn last_seek_start(&self) -> Option<usize> {
        self.start
    }

    /// Seek to a zero-based frame number. An out-of-bounds request
    /// leaves the current position unchanged.
    pub fn seek_frame(&mut self, number: u64) -> Result<SequenceFrame, DecodeError> {
        let count = self.decoder.frame_count() as u64;
        let pass = number / count;
        if pass >= u64::from(self.decoder.passes) {
            return Err(DecodeError::Invalid("frame number"));
        }
        self.seek(pass as u32, (number % count) as usize)
    }

    /// Seek to the frame containing `pts`, in decoder ticks.
    /// Intervals are half-open. Empty edits, the final end and all later timestamps
    /// are out of bounds and leave the current position unchanged.
    pub fn seek_timestamp(&mut self, pts: u64) -> Result<SequenceFrame, DecodeError> {
        let track = self.track();
        let duration = self.decoder.duration();
        let pass = pts / duration;
        if pass >= u64::from(self.decoder.passes) {
            return Err(DecodeError::Invalid("sequence timestamp"));
        }
        let index = if self.decoder.raw {
            let tick = pts % duration;
            track
                .samples()
                .partition_point(|s| s.dts <= tick)
                .checked_sub(1)
        } else {
            track.pass_frame_at_pts(pass, pts % duration)
        }
        .ok_or(DecodeError::Invalid("sequence timestamp"))?;
        self.seek(pass as u32, index)
    }

    fn seek(&mut self, pass: u32, index: usize) -> Result<SequenceFrame, DecodeError> {
        if index >= self.decoder.pass_count(pass) {
            return Err(DecodeError::Invalid("frame index"));
        }
        self.start = None;
        let decoder = &mut self.decoder;
        decoder.play_index = pass;
        let (frame, start) = decoder.advance(index, true)?;
        self.start = Some(start);
        Ok(frame)
    }
}

impl SequenceDecoder<'_> {
    pub(super) fn restart_at(
        &mut self,
        index: usize,
        timing: AvifFrameTiming,
    ) -> Result<(SequenceFrame, usize), DecodeError> {
        let mut start = self
            .track
            .nearest_sync_sample(timing.sample_index)
            .unwrap_or(0);
        // Limit redundant decoding for bad or absent sync tables (all
        // samples marked sync). Always try the start of the media last.
        const MAX_NONZERO_STARTS: usize = 3;
        let mut attempts = 0;
        loop {
            self.rewind(start);
            match self
                .preroll(start, timing)
                .and_then(|()| self.read_frame(index, timing))
            {
                Ok(frame) => return Ok((frame, start)),
                Err(e @ (DecodeError::Limit | DecodeError::Container(ItemError::Limit))) => {
                    return Err(e);
                }
                Err(e) if start == 0 => return Err(e),
                Err(_) => {
                    attempts += 1;
                    start = if attempts < MAX_NONZERO_STARTS {
                        self.track.nearest_sync_sample(start - 1).unwrap_or(0)
                    } else {
                        0
                    };
                }
            }
        }
    }

    fn preroll(&mut self, start: usize, timing: AvifFrameTiming) -> Result<(), DecodeError> {
        // Check every intervening picture, including alpha and depth.
        // Retain codec references but skip copying discarded pixel rows.
        for i in start..timing.sample_index {
            self.color.read(&self.track, i, timing.sample_end, |_| ())?;
            if let Some((ctx, track)) = self.alpha.as_mut().zip(self.track.alpha_track()) {
                ctx.read(track, i, timing.sample_end, |_| ())?;
            }
            if let Some((ctx, track)) = self.depth.as_mut().zip(self.track.depth_track()) {
                ctx.read(track, i, timing.sample_end, |_| ())?;
            }
        }
        Ok(())
    }
}

impl Iterator for SequenceCursor<'_> {
    type Item = Result<SequenceFrame, DecodeError>;

    fn next(&mut self) -> Option<Self::Item> {
        self.decoder.next()
    }
}
