// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;
use heif_core::{SequenceCodec, SequenceDecodeBudget};
use std::ops::Range;
mod fields;
use fields::{Fields, Slot};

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
    // The native decoder's surface stays valid until its next step.
    pending: Option<usize>,
}

impl Run {
    fn open(
        t: &AvcTrack<'_>,
        fields: &Fields,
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
            decoder: Decoder::new(entry, size, backend, threads, fields.delay(desc.start))?,
            input: start..end.min(desc.end),
            first: start,
            // An initial AVC IDR can be followed in decode order by
            // leading pictures displayed before it.
            next_output: start,
            budget: SequenceDecodeBudget::default(),
            pending: None,
        })
    }

    fn advance(&mut self, t: &AvcTrack<'_>, fields: &Fields, target: usize) -> Result<()> {
        loop {
            let output = if let Some(second) = self.pending.take() {
                second
            } else {
                let output = if let Some(i) = self.input.next() {
                    // FFmpeg reports a single tagged surface for two complementary
                    // fields. Charge one reorder slot and use the same tag twice.
                    let tag = if matches!(fields.at(i), Slot::Second(_)) {
                        i - 1
                    } else {
                        self.budget.submit(SequenceCodec::Avc)?;
                        i
                    };
                    let (bytes, _) = t
                        .sample_entry(i)
                        .unwrap()
                        .annex_b_sample(t.samples()[i].bytes, i == self.first)?;
                    let Some(id) = self.decoder.step(Some((&bytes, tag)))? else {
                        continue;
                    };
                    id
                } else {
                    self.decoder.step(None)?.ok_or(Error::NoOutput)?
                };
                self.budget.received(SequenceCodec::Avc);
                if output < self.first || output >= self.input.start {
                    return Err(Error::Invalid("decoder output tag"));
                }
                match fields.at(output) {
                    Slot::Frame => output,
                    Slot::First(_) if output + 1 < self.input.start => {
                        let first = if t.output_index(output) < t.output_index(output + 1) {
                            output
                        } else {
                            output + 1
                        };
                        self.pending = Some(if first == output { output + 1 } else { output });
                        first
                    }
                    _ => return Err(Error::Invalid("incomplete AVC decoder output")),
                }
            };
            if t.output_index(output) != Some(self.next_output) {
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
        fields: &Fields,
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
            Some(Run::open(
                t,
                fields,
                sample,
                end,
                1,
                DecoderBackend::Ffmpeg,
            )?)
        } else {
            None
        };
        Ok(Self {
            main: Run::open(t, fields, sample, end, threads, backend)?,
            verifier,
        })
    }

    fn image(&mut self, t: &AvcTrack<'_>, fields: &Fields, sample: usize) -> Result<PlanarImage> {
        self.main.advance(t, fields, sample)?;
        let field = fields.at(sample).field();
        let image = self.main.decoder.pixels(t.sample_color(sample), field)?;
        if let Some(check) = &mut self.verifier {
            check
                .advance(t, fields, sample)
                .map_err(|_| Error::UnverifiedReconstruction)?;
            // OpenH264 only supports 8-bit components. Compare the native
            // visible rows directly without allocating another output.
            let mut pending = image.bytes.as_slice();
            check.decoder.rows(field, |row| {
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
    fields: Fields,
    last_field: Option<Field>,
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
            fields: Fields::inspect(&track)?,
            last_field: None,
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

    /// For a separately timed field, identifies which parity was returned.
    /// Its component planes have half as many rows as a complete frame.
    /// Woven pictures return None. See [Self::last_field_order] for their order.
    pub fn last_field(&self) -> Option<Field> {
        self.last_field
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
        let end = self.fields.end(end);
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
            self.run = Some(Playback::open(
                t,
                &self.fields,
                sample,
                end,
                self.threads,
                self.backend,
            )?);
        }
        let run = self.run.as_mut().unwrap();
        let image = run.image(t, &self.fields, sample)?;
        self.field_order = Some(run.main.decoder.field_order()?);
        self.last_field = self.fields.at(sample).field();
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
