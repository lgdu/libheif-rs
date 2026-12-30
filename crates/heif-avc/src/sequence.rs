// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;
use heif_core::{SequenceCodec, SequenceDecodeBudget};
use std::ops::Range;

/// A display frame with its physical sample, pass-local index and absolute
/// presentation timestamp. Timing units are `SequenceDecoder::timescale()`.
#[derive(Debug)]
pub struct SequenceFrame {
    pub play_index: u32,
    pub index: usize,
    pub sample_index: usize,
    pub pts: u64,
    pub duration: u32,
    pub image: PlanarImage,
}

// The native decoder owns all reorder surfaces. Only the requested output
// is materialized as an owned Rust image, including during seek pre-roll.
struct Run {
    decoder: Decoder,
    input: Range<usize>,
    first: usize,
    next_output: usize,
    budget: SequenceDecodeBudget,
}

impl Run {
    fn open(
        t: &AvcTrack<'_>,
        sample: usize,
        end: usize,
        threads: u32,
        backend: DecoderBackend,
    ) -> Result<Self> {
        let desc = t
            .description_range(sample)
            .ok_or(Error::Invalid("description"))?;
        let entry = t.sample_entry(sample).ok_or(Error::Invalid("entry"))?;
        let size = t
            .sample_dimensions(sample)
            .ok_or(Error::Invalid("dimensions"))?;
        let start = t.idr_restart(sample)?;
        Ok(Self {
            decoder: Decoder::new(entry, size, backend, threads)?,
            input: start..end.min(desc.end),
            first: start,
            next_output: t.output_index(start).unwrap(),
            budget: SequenceDecodeBudget::default(),
        })
    }

    fn advance(&mut self, t: &AvcTrack<'_>, target: usize) -> Result<()> {
        loop {
            let output = if let Some(i) = self.input.next() {
                self.budget.submit(SequenceCodec::Avc)?;
                let bytes = t
                    .sample_entry(i)
                    .unwrap()
                    .annex_b(t.samples()[i].bytes, i == self.first)?;
                let Some(id) = self.decoder.step(Some((&bytes, i)))? else {
                    continue;
                };
                id
            } else {
                self.decoder.step(None)?.ok_or(Error::NoOutput)?
            };
            self.budget.received(SequenceCodec::Avc);
            if output >= self.input.start || t.output_index(output) != Some(self.next_output) {
                return Err(Error::Invalid("decoder output order"));
            }
            self.next_output += 1;
            if target == output {
                return Ok(());
            }
        }
    }
}

struct Playback {
    main: Run,
    verifier: Option<Run>,
}
impl Playback {
    fn open(
        t: &AvcTrack<'_>,
        sample: usize,
        end: usize,
        threads: u32,
        backend: DecoderBackend,
    ) -> Result<Self> {
        // OpenH264 2.6.0 may report success with wrong B-picture pixels.
        // Advance the two decoders independently since their delays can differ.
        let verifier = if backend == DecoderBackend::OpenH264 && t.has_composition_offsets() {
            if decoder_info(DecoderBackend::Ffmpeg).is_err() {
                return Err(Error::UnverifiedReconstruction);
            }
            Some(Run::open(t, sample, end, 1, DecoderBackend::Ffmpeg)?)
        } else {
            None
        };
        Ok(Self {
            main: Run::open(t, sample, end, threads, backend)?,
            verifier,
        })
    }

    fn image(&mut self, t: &AvcTrack<'_>, sample: usize) -> Result<PlanarImage> {
        self.main.advance(t, sample)?;
        let image = self.main.decoder.pixels(t.sample_color(sample))?;
        if let Some(check) = &mut self.verifier {
            check
                .advance(t, sample)
                .map_err(|_| Error::UnverifiedReconstruction)?;
            // OpenH264 only supports 8-bit components. Compare the native
            // visible rows directly without allocating another output.
            let mut pending = image.bytes.as_slice();
            check.decoder.rows(|row| {
                pending = pending
                    .strip_prefix(row)
                    .ok_or(Error::UnverifiedReconstruction)?;
                Ok(())
            })?;
            if !pending.is_empty() {
                return Err(Error::UnverifiedReconstruction);
            }
        }
        Ok(image)
    }
}

/// Decode a visual track with its edit list. Each contiguous avc1
/// description gets a new decoder, including an independent drain on exit.
/// OpenH264 on reordered tracks requires the ffmpeg feature for independent
/// pixel verification. A discrepancy returns [Error::UnverifiedReconstruction].
/// Explicit seeks return the target and leave the iterator at its successor.
pub struct SequenceDecoder<'a> {
    track: AvcTrack<'a>,
    threads: u32,
    backend: DecoderBackend,
    passes: u32,
    pass: u32,
    next: usize,
    run: Option<Playback>,
    field_order: Option<FieldOrder>,
}

impl<'a> SequenceDecoder<'a> {
    pub fn new(file: &'a [u8]) -> Result<Self> {
        Self::with_backend(file, 1, 1, DecoderBackend::Auto)
    }
    pub fn with_backend(
        file: &'a [u8],
        threads: u32,
        max_plays: u32,
        backend: DecoderBackend,
    ) -> Result<Self> {
        Self::from_track_with_backend(AvcTrack::parse(file)?, threads, max_plays, backend)
    }
    /// `threads` selects the FFmpeg slice thread count. OpenH264 uses its
    /// low-delay decode API. `max_plays` also bounds infinite edits.
    pub fn from_track_with_backend(
        track: AvcTrack<'a>,
        threads: u32,
        max_plays: u32,
        backend: DecoderBackend,
    ) -> Result<Self> {
        if !(1..=64).contains(&threads)
            || max_plays == 0
            || track.frame_count() == 0
            || track.presentation_duration() == 0
        {
            return Err(Error::Invalid("threads or playback limit"));
        }
        if track.alpha_track().is_some() || track.depth_track().is_some() {
            return Err(Error::Unsupported("auxiliary tracks"));
        }
        let passes = match track.plays {
            SequencePlays::Infinite => max_plays,
            SequencePlays::Finite(n) => n.min(max_plays.into()) as u32,
        };
        let last = u64::from(passes.checked_sub(1).ok_or(Error::Invalid("zero plays"))?);
        track
            .presentation_duration()
            .checked_mul(last)
            .and_then(|n| n.checked_add(track.pass_duration(last)))
            .ok_or(ItemError::Limit)?;
        Ok(Self {
            track,
            threads,
            backend: decoder_info(backend)?.backend,
            passes,
            pass: 0,
            next: 0,
            run: None,
            field_order: None,
        })
    }

    pub fn track(&self) -> &AvcTrack<'a> {
        &self.track
    }
    /// Field order of the last successfully returned frame, even after an
    /// edit boundary, seek or drain. None before the first output.
    pub fn last_field_order(&self) -> Option<FieldOrder> {
        self.field_order
    }

    pub fn timescale(&self) -> u32 {
        self.track.presentation_timescale()
    }
    pub fn seek_frame(&mut self, number: u64) -> Result<SequenceFrame> {
        let n = self.track.frame_count() as u64;
        self.read(number / n, (number % n) as usize)
    }
    pub fn seek_timestamp(&mut self, pts: u64) -> Result<SequenceFrame> {
        let n = self.track.presentation_duration();
        let index = self
            .track
            .pass_frame_at_pts(pts / n, pts % n)
            .ok_or(Error::Invalid("timestamp"))?;
        self.read(pts / n, index)
    }

    fn read(&mut self, pass: u64, index: usize) -> Result<SequenceFrame> {
        if pass >= self.passes.into() {
            return Err(Error::Invalid("playback pass"));
        }
        let t = &self.track;
        let timing = t
            .pass_frame_timing(pass, index)
            .ok_or(Error::Invalid("frame number"))?;
        let sample = timing.sample_index;
        let end = timing
            .sample_end
            .min(t.description_range(sample).unwrap().end);
        let rank = t.output_index(sample).unwrap();
        // Discard partially advanced state on failure. A subsequent seek
        // may still recover at another verified random access point.
        let previous = self.pass;
        self.pass = self.passes;
        if u64::from(previous) != pass
            || self
                .run
                .as_ref()
                .is_none_or(|r| r.main.next_output != rank || r.main.input.end != end)
        {
            self.run = None;
            self.run = Some(Playback::open(t, sample, end, self.threads, self.backend)?);
        }
        let run = self.run.as_mut().unwrap();
        let image = run.image(t, sample)?;
        self.field_order = Some(run.main.decoder.field_order()?);
        let play_index = pass as u32;
        if t.frame_ends_edit(index) {
            self.run = None;
        }
        if index + 1 == t.pass_frame_count(pass) {
            self.run = None;
            self.pass = play_index + 1;
            self.next = 0;
        } else {
            self.pass = play_index;
            self.next = index + 1;
        }
        Ok(SequenceFrame {
            play_index,
            index,
            sample_index: sample,
            pts: pass * t.presentation_duration() + timing.pts,
            duration: timing.duration,
            image,
        })
    }
}
impl Iterator for SequenceDecoder<'_> {
    type Item = Result<SequenceFrame>;
    fn next(&mut self) -> Option<Self::Item> {
        if self.pass >= self.passes || self.next >= self.track.pass_frame_count(self.pass.into()) {
            return None;
        }
        Some(self.read(self.pass.into(), self.next))
    }
}
