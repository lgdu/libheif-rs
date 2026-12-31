// SPDX-License-Identifier: LGPL-3.0-or-later
use crate::{DecodeError, Format, MAX_PIXELS, PlanarImage, hevc, native};
use heif_core::{HeicTrack, SequenceFrameTiming, SequencePlays};
use std::iter::FusedIterator;

mod codec;
mod seek;
#[path = "../../native/sequence_work.rs"]
mod work;
pub use seek::SequenceCursor;

/// One displayed HEIC frame. All planes are owned and retain their coded
/// bit depth. Timestamps and durations use the picture track’s presentation clock.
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
    /// True when the stored image is already associated with this frame’s Alpha.
    pub premultiplied: bool,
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
/// let timescale = decoder.timescale();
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
    /// Decode a selected track with libheif-style defaults. All tables
    /// and edits are validated even when the edit list is ignored.
    pub fn with_libheif_options(
        file: &'a [u8],
        opts: heif_core::SequenceDecodingOptions,
    ) -> Result<Self, DecodeError> {
        Self::with_backend(file, opts, crate::DecoderBackend::Auto)
    }

    /// Select a decoder for the main and auxiliary streams. The same
    /// selection is retained across seeks, edit boundaries and repetitions.
    pub fn with_backend(
        file: &'a [u8],
        opts: heif_core::SequenceDecodingOptions,
        backend: crate::DecoderBackend,
    ) -> Result<Self, DecodeError> {
        let movie = heif_core::SequenceMovie::parse_with_limits(file, opts.limits)
            .map_err(DecodeError::Container)?;
        let mut track = movie
            .heic_track(opts.track_id)
            .map_err(DecodeError::Container)?;
        if opts.ignore_sequence_editlist {
            track = track.without_edits().map_err(DecodeError::Container)?;
        }
        Self::from_track_with_backend(
            track,
            opts.num_codec_threads.max(1),
            opts.max_plays,
            backend,
        )
    }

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
        Self::open(bytes, None, threads, max_plays)
    }

    /// Select a visual track by ID. Zero requests the first main visual track.
    pub fn with_track(
        bytes: &'a [u8],
        id: u32,
        threads: u32,
        max_plays: u32,
    ) -> Result<Self, DecodeError> {
        Self::open(bytes, Some(id), threads, max_plays)
    }

    fn open(
        bytes: &'a [u8],
        id: Option<u32>,
        threads: u32,
        max_plays: u32,
    ) -> Result<Self, DecodeError> {
        let track = match id {
            Some(id) => HeicTrack::parse_track(bytes, id),
            None => HeicTrack::parse(bytes),
        }
        .map_err(DecodeError::Container)?;
        Self::from_track(track, threads, max_plays)
    }

    /// Decode a previously validated timeline, including a single decoder run.
    pub fn from_track(
        track: HeicTrack<'a>,
        threads: u32,
        max_plays: u32,
    ) -> Result<Self, DecodeError> {
        Self::from_track_with_backend(track, threads, max_plays, crate::DecoderBackend::Auto)
    }

    /// Select a decoder for a validated HEVC run.
    pub fn from_track_with_backend(
        track: HeicTrack<'a>,
        threads: u32,
        max_plays: u32,
        backend: crate::DecoderBackend,
    ) -> Result<Self, DecodeError> {
        let backend = crate::decoder_info(backend)?.backend;
        if !(1..=64).contains(&threads) {
            return Err(DecodeError::Invalid("thread count"));
        }
        if max_plays == 0 {
            return Err(DecodeError::Invalid("playback limit"));
        }
        let passes = match track.plays {
            SequencePlays::Finite(n) => n.min(u64::from(max_plays)) as u32,
            SequencePlays::Infinite => max_plays,
        };
        let last = u64::from(passes - 1);
        track
            .presentation_duration()
            .checked_mul(last)
            .and_then(|elapsed| elapsed.checked_add(track.pass_duration(last)))
            .ok_or(DecodeError::Limit)?;
        let color = Stream::new(&track, threads, backend)?;
        let alpha = track
            .alpha_track()
            .map(|t| Stream::new(t, 1, backend))
            .transpose()?;
        let depth = track
            .depth_track()
            .map(|t| Stream::new(t, 1, backend))
            .transpose()?;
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

    /// Displayed frames in the first pass.
    pub fn frame_count(&self) -> usize {
        self.track.frame_count()
    }

    /// Exact presentation ticks per second for frame times and seeks.
    pub fn timescale(&self) -> u32 {
        self.track.presentation_timescale()
    }

    /// Duration of the first pass in presentation ticks, including gaps.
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
        let count = self.track.pass_frame_count(self.play.into());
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
        let image = self.color.decode(&self.track, self.play, index, start)?;
        let alpha = self
            .alpha
            .as_mut()
            .zip(self.track.alpha_track())
            .map(|(stream, t)| stream.decode(t, self.play, index, start))
            .transpose()?;
        let depth = self
            .depth
            .as_mut()
            .zip(self.track.depth_track())
            .map(|(stream, t)| stream.decode(t, self.play, index, start))
            .transpose()?;
        Ok(SequenceFrame {
            premultiplied: self.track.is_premultiplied(),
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
        let timing = self.track.pass_frame_timing(self.play.into(), index)?;
        if self.track.frame_is_reverse(index) {
            return Some(self.restart_at(index, timing).map(|(frame, _)| frame));
        }
        Some(self.advance(index, timing, 0))
    }
}

impl FusedIterator for SequenceDecoder<'_> {}

struct Stream {
    work: work::Work,
    format: Format,
    threads: u32,
    decoder: Option<codec::Codec>,
    backend: crate::DecoderBackend,
    next_input: usize,
}

impl Stream {
    fn new(
        track: &HeicTrack<'_>,
        threads: u32,
        backend: crate::DecoderBackend,
    ) -> Result<Self, DecodeError> {
        if track
            .width
            .checked_mul(track.height)
            .ok_or(DecodeError::Limit)?
            > MAX_PIXELS
        {
            return Err(DecodeError::Limit);
        }
        Ok(Self {
            format: hevc::track_format(track, 0)?,
            threads,
            decoder: None,
            backend,
            next_input: 0,
            work: work::Work::default(),
        })
    }

    fn decode(
        &mut self,
        track: &HeicTrack<'_>,
        pass: u32,
        index: usize,
        start: usize,
    ) -> Result<PlanarImage, DecodeError> {
        let timing = track
            .pass_frame_timing(pass.into(), index)
            .ok_or(DecodeError::Invalid("auxiliary frame"))?;
        let rank = track.output_index(timing.sample_index).unwrap();
        let range = track.description_range(timing.sample_index).unwrap();
        let end = timing.sample_end.min(range.end);
        let start = start.max(range.start);
        if self.decoder.is_none() {
            self.format = hevc::track_format(track, range.start)?;
            let mut decoder = codec::Codec::new(self.backend, self.threads)?;
            for nal in track.sample_entry(range.start).unwrap().config_nals() {
                decoder.push(nal)?;
            }
            self.decoder = Some(decoder);
            self.work = work::Work::default();
            self.next_input = track.sample_in_output_order(start).unwrap();
            if self.next_input != start {
                self.restart_with_leading(track, start, end)?;
            }
            for i in start..rank {
                if track.samples()[i].duration != 0 {
                    self.read(track, i, end, |_| Ok(()))?;
                }
            }
        }
        let frame = self.read(track, rank, end, |pic| Ok(pic.to_planar()?))?;
        if track.frame_is_reverse(index)
            || track.frame_ends_edit(index)
            || track.samples()[rank + 1..range.end]
                .iter()
                .all(|s| s.duration == 0)
            || index + 1 == track.pass_frame_count(pass.into())
        {
            // References past a clipped B picture are part of the submitted
            // prefix. Drain and verify their tags without rendering them.
            let mut remaining = end - (rank + 1);
            for i in rank + 1..track.samples().len() {
                if remaining == 0 {
                    break;
                }
                if track.sample_in_output_order(i).unwrap() < end {
                    if track.samples()[i].duration != 0 {
                        self.read(track, i, end, |_| Ok(()))?;
                    }
                    remaining -= 1;
                }
            }
            let mut finished = self.decoder.take().expect("active HEVC decoder");
            if self.next_input != end || remaining != 0 {
                return Err(DecodeError::Invalid("incomplete HEVC edit"));
            }
            finished.check_end(track, self.format)?;
        }
        Ok(frame)
    }

    // Leading pictures follow an IRAP in decode order but precede it
    // in output order. At a fresh restart RASL pictures need references
    // we do not have. RADL pictures are decodable and may be references
    // themselves. Feed them and verify their output without rendering it.
    fn restart_with_leading(
        &mut self,
        track: &HeicTrack<'_>,
        start: usize,
        end: usize,
    ) -> Result<(), DecodeError> {
        let first = self.next_input;
        if first > start || start - first > 32 {
            return Err(DecodeError::Invalid("HEVC restart ordering"));
        }
        let decoder = self.decoder.as_mut().expect("active HEVC decoder");
        let prefix = track.sample_entry(first).unwrap().nal_length_size;
        self.work.check()?;
        let first_data = track.packet_data(first).map_err(DecodeError::Container)?;
        let irap = hevc::submit_sample(
            decoder_packet(track, first, &first_data)?,
            prefix,
            false,
            |nal| decoder.push_at(nal, first as i64 + 1),
        )?;
        drop(first_data);
        self.work.submitted()?;
        let mut discard = 0u32;
        for n in first + 1..=start {
            let rank = track.output_index(n).unwrap();
            if !(first..start).contains(&rank) {
                return Err(DecodeError::Invalid("non-contiguous HEVC leading pictures"));
            }
            let data = track.packet_data(n).map_err(DecodeError::Container)?;
            let bytes = decoder_packet(track, n, &data)?;
            let kind = hevc::submit_sample(bytes, prefix, false, |_| Ok(()))?;
            match (irap, kind) {
                (16 | 21, 8 | 9) => {} // RASL
                (16 | 17 | 19 | 21, 6 | 7) => {
                    // RADL
                    self.work.check()?;
                    hevc::submit_sample(bytes, prefix, false, |nal| {
                        decoder.push_at(nal, n as i64 + 1)
                    })?;
                    self.work.submitted()?;
                    discard |= 1 << (rank - first);
                }
                _ => return Err(DecodeError::Invalid("unexpected HEVC leading picture")),
            }
        }
        self.next_input = start + 1;
        if self.next_input == end {
            decoder.flush()?;
        }
        for i in first..start {
            if discard & (1 << (i - first)) != 0 {
                self.read(track, i, end, |_| Ok(()))?;
            }
        }
        Ok(())
    }

    fn read<T>(
        &mut self,
        track: &HeicTrack<'_>,
        index: usize,
        end: usize,
        consume: fn(crate::PlaneView<'_>) -> Result<T, DecodeError>,
    ) -> Result<T, DecodeError> {
        let physical = track.sample_in_output_order(index).unwrap();
        let decoder = self.decoder.as_mut().expect("active HEVC decoder");
        // Pull before submitting more data. libde265 may delay output until
        // a subsequent sample, including the final flush. Never cross a cut.
        loop {
            if let Some(output) = decoder.receive(track, physical, self.format, consume)? {
                self.work.received();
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
            self.work.check()?;
            let n = self.next_input;
            let data = track.packet_data(n).map_err(DecodeError::Container)?;
            let bytes = decoder_packet(track, n, &data)?;
            hevc::submit_sample(
                bytes,
                track.sample_entry(n).unwrap().nal_length_size,
                n == track.description_range(n).unwrap().start,
                |nal| decoder.push_at(nal, n as i64 + 1),
            )?;
            self.work.submitted()?;
            self.next_input += 1;
            if self.next_input == end {
                decoder.flush()?;
            }
        }
    }
}

// The active entry has already supplied all parameter NALs at the start
// of this decoder run. Do not push them twice at a repeated IDR.
fn decoder_packet<'a>(
    track: &HeicTrack<'_>,
    index: usize,
    data: &'a [u8],
) -> Result<&'a [u8], DecodeError> {
    let entry = track
        .sample_entry(index)
        .ok_or(DecodeError::Invalid("HEVC sample"))?;
    Ok(entry.sample_parts(data).map_err(DecodeError::Container)?.1)
}
