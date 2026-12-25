// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{DecodeError, HeicTrack, SequenceDecoder, SequenceFrame, hevc};
use heif_core::ItemError;

/// Random access to an edited HEIC timeline. A seek returns the requested
/// frame and leaves `next()` at its successor. A new seek is allowed after
/// EOF or a decode error.
///
/// ```no_run
/// # fn example(data: &[u8]) -> Result<(), heif_heic::DecodeError> {
/// let mut cursor = heif_heic::SequenceDecoder::new(data)?.into_cursor();
/// let first = cursor.seek_frame(0)?;
/// let last_tick = first.pts + u64::from(first.duration) - 1;
/// assert_eq!(cursor.seek_timestamp(last_tick)?.index, first.index);
/// let next = cursor.next().transpose()?;
/// # Ok(()) }
/// ```
pub struct SequenceCursor<'a> {
    decoder: SequenceDecoder<'a>,
    start: Option<usize>,
}

impl<'a> SequenceDecoder<'a> {
    /// Enable seeking without reparsing or advancing the current position.
    pub fn into_cursor(self) -> SequenceCursor<'a> {
        SequenceCursor {
            decoder: self,
            start: None,
        }
    }

    fn reset_streams(&mut self) {
        self.color.decoder = None;
        for stream in [&mut self.alpha, &mut self.depth].into_iter().flatten() {
            stream.decoder = None;
        }
    }
}

impl<'a> SequenceCursor<'a> {
    /// Ticks per second for [Self::seek_timestamp] and returned frames.
    pub fn timescale(&self) -> u32 {
        self.decoder.timescale()
    }

    /// The unmodified sample index and edited timeline.
    pub fn track(&self) -> &HeicTrack<'a> {
        self.decoder.track()
    }

    /// Picture track physical sample of the last common restart. Other tracks
    /// can place the same presentation instant at a different physical index.
    /// A failed decode clears it. Invalid positions leave it unchanged.
    pub fn last_seek_start(&self) -> Option<usize> {
        self.start
    }

    /// Seek by absolute zero-based display number across the allowed passes.
    /// Out-of-range requests leave playback unchanged.
    pub fn seek_frame(&mut self, number: u64) -> Result<SequenceFrame, DecodeError> {
        let count = self.decoder.frame_count() as u64;
        let pass = number / count;
        if pass >= u64::from(self.decoder.passes) {
            return Err(DecodeError::Invalid("frame number"));
        }
        self.seek(pass as u32, (number % count) as usize)
    }

    /// Seek by absolute presentation ticks, including playback repetitions. Intervals
    /// contain their start and exclude their end. Gaps and out-of-range
    /// requests leave playback unchanged.
    pub fn seek_timestamp(&mut self, pts: u64) -> Result<SequenceFrame, DecodeError> {
        let duration = self.decoder.duration();
        let pass = pts / duration;
        if pass >= u64::from(self.decoder.passes) {
            return Err(DecodeError::Invalid("sequence timestamp"));
        }
        let index = self
            .track()
            .pass_frame_at_pts(pass, pts % duration)
            .ok_or(DecodeError::Invalid("sequence timestamp"))?;
        self.seek(pass as u32, index)
    }

    fn seek(&mut self, pass: u32, index: usize) -> Result<SequenceFrame, DecodeError> {
        let timing = self
            .track()
            .pass_frame_timing(pass.into(), index)
            .ok_or(DecodeError::Invalid("frame index"))?;
        self.start = None;
        self.decoder.play = pass;
        let (frame, start) = self.decoder.restart_at(index, timing)?;
        self.start = Some(start);
        Ok(frame)
    }
}

impl SequenceDecoder<'_> {
    pub(super) fn restart_at(
        &mut self,
        index: usize,
        timing: heif_core::SequenceFrameTiming,
    ) -> Result<(SequenceFrame, usize), DecodeError> {
        let decoder = self;
        decoder.next = decoder.frame_count();
        decoder.reset_streams();
        // Skip inter pictures mislabeled as sync without opening a codec.
        // Bound expensive decode retries, always leaving a final attempt at 0.
        let mut limit = decoder.track.output_index(timing.sample_index).unwrap();
        for attempt in 0..=3 {
            let start = if attempt < 3 {
                restart_point(&decoder.track, limit)?
            } else {
                0
            };
            match decoder.advance(index, timing, start) {
                Ok(frame) => {
                    return Ok((frame, decoder.track.sample_in_output_order(start).unwrap()));
                }
                Err(error) => {
                    decoder.reset_streams();
                    if start == 0
                        || matches!(
                            error,
                            DecodeError::Limit | DecodeError::Container(ItemError::Limit)
                        )
                    {
                        return Err(error);
                    }
                    limit = start - 1;
                }
            }
        }
        unreachable!("the last attempt starts at sample zero")
    }
}

fn restart_point(track: &HeicTrack<'_>, mut limit: usize) -> Result<usize, DecodeError> {
    // Search backwards in output order: a CRA precedes its RASL pictures
    // in the file, but cannot supply those pictures after a random restart.
    while let Some(index) = track.nearest_sync_sample(track.sample_in_output_order(limit).unwrap())
    {
        let rank = track.output_index(index).unwrap();
        if rank == 0 {
            break;
        }
        let mut valid = true;
        for t in [Some(track), track.alpha_track(), track.depth_track()]
            .into_iter()
            .flatten()
        {
            let physical = t.sample_in_output_order(rank).unwrap();
            match hevc::can_start(t, physical) {
                Ok(true) => {}
                Err(DecodeError::Limit) => return Err(DecodeError::Limit),
                _ => {
                    valid = false;
                    break;
                }
            }
        }
        if valid {
            return Ok(rank);
        }
        limit = rank - 1;
    }
    Ok(0)
}

impl Iterator for SequenceCursor<'_> {
    type Item = Result<SequenceFrame, DecodeError>;
    fn next(&mut self) -> Option<Self::Item> {
        self.decoder.next()
    }
}
