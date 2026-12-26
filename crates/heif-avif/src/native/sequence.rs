// SPDX-License-Identifier: LGPL-3.0-or-later
use crate::{DecodeError, PlanarImage};
use heif_core::{AvifFrameTiming, AvifTrack, SequencePlays};

mod codec;
mod seek;
use codec::Decoder;
pub use seek::SequenceCursor;

/// An owned, native-depth frame. Divide `pts` and `duration` by the
/// decoder's [SequenceDecoder::timescale] to convert presentation ticks to seconds.
#[derive(Debug)]
pub struct SequenceFrame {
    /// Zero-based playback pass. PTS is cumulative across passes.
    pub play_index: u32,
    /// Zero-based display number within this pass.
    pub index: usize,
    /// Physical sample number before applying edits.
    pub sample_index: usize,
    pub pts: u64,
    pub duration: u32,
    pub image: PlanarImage,
    /// True when the stored image is already associated with this frame’s Alpha.
    pub premultiplied: bool,
    /// Native monochrome codes. The bitstream's range is preserved.
    pub alpha: Option<PlanarImage>,
    /// Synchronized native depth samples, independent of alpha.
    pub depth: Option<PlanarImage>,
}

impl SequenceFrame {
    /// Expand limited-range coverage at native precision, as libavif does.
    /// This leaves color, depth, absent and already full-range alpha alone.
    pub fn expand_alpha_to_full_range(&mut self) -> Result<(), DecodeError> {
        let Some(alpha) = self.alpha.as_mut() else {
            return Ok(());
        };
        if alpha.source_color.full_range {
            return Ok(());
        }
        if alpha.format.plane_count() != 1
            || crate::PlanarInfo::required_bytes(alpha.width, alpha.height, alpha.format)
                != Some(alpha.bytes.len())
        {
            return Err(DecodeError::Invalid("alpha layout"));
        }
        let bits = alpha.format.bit_depth();
        if bits == 8 {
            for b in &mut alpha.bytes {
                *b = crate::hdr::full_alpha(u16::from(*b), bits, false) as u8;
            }
        } else {
            for pair in alpha.bytes.chunks_exact_mut(2) {
                let code = u16::from_le_bytes([pair[0], pair[1]]);
                pair.copy_from_slice(&crate::hdr::full_alpha(code, bits, false).to_le_bytes());
            }
        }
        alpha.source_color.full_range = true;
        Ok(())
    }
}

/// Playback limits. Defaults to one edited pass with one low-latency worker.
#[derive(Clone, Copy, Debug)]
pub struct SequenceOptions {
    /// Number of dav1d worker threads for color (1 to 64).
    pub threads: u32,
    /// Limit on playback passes, including the initial one.
    pub max_plays: u32,
    /// dav1d color frame delay (1 to 16, at most `threads`). Frame
    /// parallelism costs memory and input latency. dav1d may also hold
    /// one compressed packet while processing a multi-OBU sample.
    pub frame_delay: u32,
    /// Decode the physical sample table once. Edits are still validated.
    pub ignore_edit_list: bool,
}

impl Default for SequenceOptions {
    fn default() -> Self {
        Self {
            threads: 1,
            max_plays: 1,
            frame_delay: 1,
            ignore_edit_list: false,
        }
    }
}

/// Sequential playback of an AV1 picture track with optional alpha and depth.
/// Use [Self::into_cursor] for random access and resuming after a seek.
///
/// The decoder borrows the file and retains AV1 references between calls.
/// The default is one pass, even for a looping file. An error ends the
/// iterator. This entry point never falls back to a static primary item.
///
/// ```no_run
/// # fn example(file: &[u8]) -> Result<(), heif_avif::DecodeError> {
/// let decoder = heif_avif::SequenceDecoder::new(file)?;
/// let scale = decoder.timescale();
/// for frame in decoder {
///     let frame = frame?;
///     println!("frame {} at {}/{} s", frame.index, frame.pts, scale);
/// }
/// # Ok(()) }
/// ```
pub struct SequenceDecoder<'a> {
    track: AvifTrack<'a>,
    color: Decoder,
    alpha: Option<Decoder>,
    depth: Option<Decoder>,
    play_index: u32,
    passes: u32,
    next_index: usize,
    restart: bool,
    raw: bool,
    mapped: bool,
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
        let track = movie
            .avif_track(opts.track_id)
            .map_err(DecodeError::Container)?;
        Self::from_selected(
            track,
            SequenceOptions {
                threads: opts.num_codec_threads,
                frame_delay: 1,
                max_plays: opts.max_plays,
                ignore_edit_list: opts.ignore_sequence_editlist,
            },
            true,
            backend,
        )
    }

    /// Decode one edited pass with one thread.
    pub fn new(file: &'a [u8]) -> Result<Self, DecodeError> {
        Self::with_threads(file, 1)
    }

    /// Decode one edited pass with 1 to 64 dav1d threads.
    pub fn with_threads(file: &'a [u8], threads: u32) -> Result<Self, DecodeError> {
        Self::with_playback(file, threads, 1)
    }

    /// Repeat the edited timeline up to a positive limit including the
    /// first pass. A non-looping track still plays only once. No pass is
    /// cached. All AV1 references are reset before the next pass.
    pub fn with_playback(
        file: &'a [u8],
        threads: u32,
        max_plays: u32,
    ) -> Result<Self, DecodeError> {
        Self::with_options(
            file,
            SequenceOptions {
                threads,
                max_plays,
                ..Default::default()
            },
        )
    }

    /// Decode an edited presentation or the original sample table.
    pub fn with_options(file: &'a [u8], options: SequenceOptions) -> Result<Self, DecodeError> {
        Self::open(file, options, None)
    }

    /// Decode standard AVIF or an old two-`pict` movie whose primary and
    /// explicit still Alpha share both initial AV1 samples with the tracks.
    /// This opt-in never treats an untyped monochrome track alone as Alpha.
    pub fn with_legacy_alpha(
        file: &'a [u8],
        options: SequenceOptions,
    ) -> Result<Self, DecodeError> {
        let track = AvifTrack::parse_with_legacy_alpha(file).map_err(DecodeError::Container)?;
        Self::from_track(track, options)
    }

    /// Select a visual track by ID. Zero requests the first main visual track.
    pub fn with_track(
        file: &'a [u8],
        id: u32,
        threads: u32,
        max_plays: u32,
    ) -> Result<Self, DecodeError> {
        Self::with_track_options(
            file,
            id,
            SequenceOptions {
                threads,
                max_plays,
                ..Default::default()
            },
        )
    }

    pub fn with_track_options(
        file: &'a [u8],
        id: u32,
        options: SequenceOptions,
    ) -> Result<Self, DecodeError> {
        Self::open(file, options, Some(id))
    }

    fn open(
        file: &'a [u8],
        options: SequenceOptions,
        id: Option<u32>,
    ) -> Result<Self, DecodeError> {
        let track = match id {
            Some(id) => AvifTrack::parse_track(file, id),
            None => AvifTrack::parse(file),
        }
        .map_err(DecodeError::Container)?;
        Self::from_track(track, options)
    }

    /// Decode a validated track or one contiguous run of a mixed movie.
    pub fn from_track(track: AvifTrack<'a>, options: SequenceOptions) -> Result<Self, DecodeError> {
        Self::from_track_with_backend(track, options, crate::DecoderBackend::Auto)
    }

    /// Select a decoder for a validated AV1 run. Explicit frame_delay is
    /// dav1d-specific. Other decoders manage their own frame latency.
    pub fn from_track_with_backend(
        track: AvifTrack<'a>,
        options: SequenceOptions,
        backend: crate::DecoderBackend,
    ) -> Result<Self, DecodeError> {
        Self::from_selected(track, options, false, backend)
    }
    fn from_selected(
        track: AvifTrack<'a>,
        options: SequenceOptions,
        allow_auto: bool,
        backend: crate::DecoderBackend,
    ) -> Result<Self, DecodeError> {
        let SequenceOptions {
            threads,
            max_plays,
            frame_delay,
            ignore_edit_list,
        } = options;
        if threads > 64 || (threads == 0 && !allow_auto) {
            return Err(DecodeError::Invalid("thread count"));
        }
        if !(1..=threads.clamp(1, 16)).contains(&frame_delay) {
            return Err(DecodeError::Invalid("frame delay"));
        }
        if max_plays == 0 {
            return Err(DecodeError::Invalid("playback limit"));
        }
        let backend = crate::decoder_info(backend)?.backend;
        if backend != crate::backend::DEFAULT && frame_delay != 1 {
            return Err(DecodeError::Unsupported(
                "dav1d frame delay on alternative decoder",
            ));
        }
        let mapped = [Some(&track), track.alpha_track(), track.depth_track()]
            .into_iter()
            .flatten()
            .any(AvifTrack::has_composition_offsets);
        let passes = if ignore_edit_list {
            1
        } else {
            match track.plays {
                SequencePlays::Infinite => max_plays,
                SequencePlays::Finite(n) => n.min(u64::from(max_plays)) as u32,
            }
        };
        if !ignore_edit_list {
            let last = u64::from(passes - 1);
            track
                .presentation_duration()
                .checked_mul(last)
                .and_then(|elapsed| elapsed.checked_add(track.pass_duration(last)))
                .ok_or(DecodeError::Limit)?;
        }
        // Decode tracks sequentially. The auxiliary contexts never start
        // their own worker pools and retain only their own AV1 references.
        let color = Decoder::new(&track, threads, frame_delay, backend)?;
        let alpha = track
            .alpha_track()
            .map(|t| Decoder::new(t, 1, 1, backend))
            .transpose()?;
        let depth = track
            .depth_track()
            .map(|t| Decoder::new(t, 1, 1, backend))
            .transpose()?;
        Ok(Self {
            track,
            color,
            alpha,
            depth,
            play_index: 0,
            passes,
            next_index: 0,
            restart: true,
            raw: ignore_edit_list,
            mapped,
        })
    }

    /// The validated sample index and clocks, available before decoding.
    pub fn track(&self) -> &AvifTrack<'a> {
        &self.track
    }

    /// Displayed frames in the first pass with the current edit-list policy.
    pub fn frame_count(&self) -> usize {
        if self.raw {
            self.track.samples().len()
        } else {
            self.track.frame_count()
        }
    }

    /// Duration of the first pass in [Self::timescale] ticks.
    pub fn duration(&self) -> u64 {
        if self.raw {
            self.track.duration
        } else {
            self.track.presentation_duration()
        }
    }

    /// Ticks per second used by this decoder, accounting for raw playback.
    pub fn timescale(&self) -> u32 {
        if self.raw {
            self.track.timescale
        } else {
            self.track.presentation_timescale()
        }
    }

    fn pass_count(&self, pass: u32) -> usize {
        if self.raw {
            self.track.samples().len()
        } else {
            self.track.pass_frame_count(pass.into())
        }
    }

    /// Submitted color samples awaiting display after the last successful
    /// read. A seek or a new edit discards outstanding decoder state.
    pub fn pending_samples(&self) -> usize {
        self.color.pending
    }

    fn timing(&self, index: usize) -> AvifFrameTiming {
        if self.raw {
            let sample = self.track.samples()[index];
            AvifFrameTiming {
                sample_index: index,
                sample_end: self.track.samples().len(),
                pts: sample.dts,
                duration: sample.decode_duration,
            }
        } else {
            self.track
                .pass_frame_timing(self.play_index.into(), index)
                .expect("validated presentation index")
        }
    }

    fn rewind(&mut self, start: usize) {
        self.color.rewind(start);
        for decoder in [&mut self.alpha, &mut self.depth].into_iter().flatten() {
            decoder.rewind(start);
        }
    }

    fn read_frame(
        &mut self,
        index: usize,
        timing: AvifFrameTiming,
    ) -> Result<SequenceFrame, DecodeError> {
        let AvifFrameTiming {
            sample_index,
            sample_end,
            pts,
            duration,
        } = timing;
        // AV1 temporal units are returned in physical order by dav1d. Each
        // auxiliary can have its own mapping from display to physical order.
        let rank = self.track.output_index(sample_index).unwrap();
        let decode = |ctx: &mut Decoder, t: &AvifTrack<'_>| {
            if self.mapped {
                let physical = t
                    .sample_in_output_order(rank)
                    .ok_or(DecodeError::Invalid("AV1 display index"))?;
                ctx.at_physical(t, physical)
            } else {
                ctx.decode(t, sample_index, sample_end)
            }
        };
        let image = decode(&mut self.color, &self.track)?;
        let alpha = self
            .alpha
            .as_mut()
            .zip(self.track.alpha_track())
            .map(|(ctx, track)| decode(ctx, track))
            .transpose()?;
        let depth = self
            .depth
            .as_mut()
            .zip(self.track.depth_track())
            .map(|(ctx, track)| decode(ctx, track))
            .transpose()?;
        Ok(SequenceFrame {
            premultiplied: self.track.is_premultiplied(),
            play_index: self.play_index,
            index,
            sample_index,
            pts: u64::from(self.play_index) * self.duration() + pts,
            duration,
            image,
            alpha,
            depth,
        })
    }

    fn advance(
        &mut self,
        index: usize,
        restart: bool,
    ) -> Result<(SequenceFrame, usize), DecodeError> {
        // Never retry a partially consumed packet, even after an unwind.
        let len = self.pass_count(self.play_index);
        self.next_index = len;
        let timing = self.timing(index);
        let (frame, start) = if restart && !self.mapped {
            self.restart_at(index, timing)?
        } else {
            (self.read_frame(index, timing)?, self.color.start)
        };
        self.restart = timing.sample_index + 1 == timing.sample_end;
        if index + 1 == len && self.play_index + 1 < self.passes {
            self.play_index += 1;
            self.next_index = 0;
        } else {
            self.next_index = index + 1;
        }
        Ok((frame, start))
    }
}

impl Iterator for SequenceDecoder<'_> {
    type Item = Result<SequenceFrame, DecodeError>;

    fn next(&mut self) -> Option<Self::Item> {
        let index = self.next_index;
        (index < self.pass_count(self.play_index))
            .then(|| self.advance(index, self.restart).map(|(f, _)| f))
    }
}

impl std::iter::FusedIterator for SequenceDecoder<'_> {}
