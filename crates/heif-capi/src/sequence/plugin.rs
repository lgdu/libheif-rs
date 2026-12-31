// SPDX-License-Identifier: LGPL-3.0-or-later
//! Sequence plugins have two clocks: the next input packet, and the next
//! visible output. Poll the decoder that received the data, including during
//! a description change. An empty poll is not an end-of-sequence marker.
use super::*;
use crate::{
    limits::Limits,
    options::{Options, Settings},
    plugins::{self, Selected, Stream},
};
use heif_core::MixedTrack;
mod packet;

const MISSING: Error = error(11, 0, c"No decoder with that ID found.");
const INCOMPLETE: Error = error(7, 0, c"Did not decode all frames");
const EXCEEDED: Error = error(2, 1000, c"Sequence decoder work limit exceeded");

fn format(kind: [u8; 4]) -> Option<usize> {
    Some(match &kind {
        b"hvc1" | b"hev1" => 1,
        b"avc1" => 2,
        b"mjpg" => 3,
        b"av01" => 4,
        b"vvc1" => 5,
        b"j2ki" => 7,
        _ => return None,
    })
}

struct Active {
    stream: Stream,
    run_start: usize,
    format: usize,
    flushed: bool,
}

struct Lane {
    chunks: Vec<usize>,
    reader: Option<Arc<crate::reader::Stream>>,
    split: bool,
    plugins: Vec<Option<(usize, Selected)>>,
    active: Option<Active>,
    // Work is charged per codec, across changes of description and loops.
    debt: [u8; 8],
    input: u64,
    output: u64,
}

impl Lane {
    unsafe fn new(
        movie: &SequenceMovie,
        t: &MixedTrack,
        reader: Option<&Arc<crate::reader::Stream>>,
        options: *const Options,
    ) -> Result<Self, Error> {
        let track = movie.track(t.id).ok_or(BAD)?;
        let mut plugins = Vec::new();
        for desc in track.descriptions() {
            plugins.push(format(desc.kind).and_then(|fmt| {
                // SAFETY: the options are only borrowed while opening the session.
                unsafe { plugins::select_format(fmt as i32, options) }.map(|p| (fmt, p))
            }));
        }
        let chunks = if reader.is_some() {
            Vec::new()
        } else {
            movie.sample_chunk_starts(t.id).map_err(Failure::from)?
        };
        Ok(Self {
            plugins,
            reader: reader.cloned(),
            chunks,
            split: t
                .description_range(0)
                .is_some_and(|run| run.end < t.samples().len()),
            active: None,
            debt: [0; 8],
            input: 0,
            output: 0,
        })
    }

    // A callback may consume a packet or a delayed picture even on failure.
    // Drop the private session and its canvases together. The next call
    // uses the unchanged public ordinal to select a fresh sync point.
    fn discard(&mut self) {
        self.active = None;
        self.input = 0;
        self.output = 0;
        self.debt.fill(0);
    }

    fn covers(&self, track: &MixedTrack) -> bool {
        track.samples().iter().all(|sample| {
            self.plugins
                .get(sample.description_index as usize - 1)
                .is_some_and(Option::is_some)
        })
    }

    fn output(
        &mut self,
        t: &MixedTrack,
        target: u64,
        passes: u64,
        settings: &Settings,
        limits: Limits,
    ) -> Result<(Image, usize), Error> {
        let n = t.samples().len() as u64;
        let frames = t.frame_count() as u64;
        if frames == 0 || target >= frames * passes {
            return Err(END);
        }
        // Raw reads through an alias advance the public cursor without feeding
        // this plugin. Restart at the previous sync point, never in the middle
        // of a dependency chain. A flushed instance cannot receive more data.
        if self.output != target {
            let jump = if t.has_composition_offsets() {
                0
            } else {
                t.nearest_sync_sample((target % frames) as usize)
                    .unwrap_or(0) as u64
            };
            self.active = None;
            self.input = (target / frames) * n + jump;
            self.output = (target / frames) * frames + jump;
        }
        loop {
            let (mut image, user) = self.pull(t, n * passes, settings, limits)?;
            let physical = t
                .frame_timing((self.output % frames) as usize)
                .ok_or(BAD)?
                .sample_index;
            let dimensions = t.sample_dimensions(physical).ok_or(BAD)?;
            if (image.width, image.height) != dimensions || user >= t.samples().len() {
                return Err(Failure::Invalid.into());
            }
            image.retain_frame(settings.budget.as_ref().ok_or(BAD)?)?;
            self.output += 1;
            if self.output > target {
                return Ok((image, user));
            }
        }
    }

    fn pull(
        &mut self,
        t: &MixedTrack,
        end: u64,
        settings: &Settings,
        limits: Limits,
    ) -> Result<(Image, usize), Error> {
        loop {
            let index = (self.input % t.samples().len() as u64) as usize;
            let sample = &t.samples()[index];
            let done = self.input >= end;
            let run_start = t.description_range(index).ok_or(BAD)?.start;
            if let Some(a) = &mut self.active {
                if let Some(frame) = a.stream.poll()? {
                    self.debt[a.format] = self.debt[a.format].saturating_sub(2);
                    return Ok(frame);
                }
                // Upstream creates one decoder per contiguous run of a
                // description. A-B-A wraps to a different decoder even though
                // the last and first description numbers are equal.
                let switching = run_start != a.run_start || (index == 0 && self.split);
                if !a.flushed && (done || switching) {
                    a.stream.flush()?;
                    a.flushed = true;
                    continue;
                }
                if a.flushed {
                    if done {
                        return Err(INCOMPLETE);
                    }
                    // Delayed output has been exhausted. Free the old instance
                    // before invoking the factory of the next description.
                    self.active = None;
                }
            }
            if done {
                return Err(INCOMPLETE);
            }
            let (fmt, plugin) = self
                .plugins
                .get(sample.description_index as usize - 1)
                .and_then(Option::as_ref)
                .ok_or(MISSING)?;
            let max = match fmt {
                3 | 7 => 1,
                5 => 64,
                _ => 32,
            };
            if self.debt[*fmt] >= max {
                return Err(EXCEEDED);
            }
            let (w, h) = t.sample_dimensions(index).ok_or(BAD)?;
            if let Some(budget) = &settings.budget {
                budget.check_pixels(w, h)?;
            }
            if limits.max_image_size_pixels != 0
                && u64::from(w) * u64::from(h) > limits.max_image_size_pixels
            {
                return Err(Failure::Limit.into());
            }
            // Read at submission time, including after a failed flush.
            // The current ordinal advances only after a successful push.
            let mut input = None;
            let chunks = if let Some(reader) = &self.reader {
                let map = reader.coded.as_ref().ok_or(BAD)?;
                let (range, _) = map.packet(t.id, index).map_err(Failure::from)?;
                let cost = settings.budget.as_ref().ok_or(BAD)?.retain(range.len())?;
                let raw = reader.read_packet(range, range.len())?;
                input = Some((raw, cost));
                map.chunks(t.id).map_err(Failure::from)?
            } else {
                self.chunks.as_slice()
            };
            let first = self.active.is_none() || chunks.binary_search(&index).is_ok();
            let bytes = packet::assemble(
                t.sample_entry(index).ok_or(BAD)?,
                input
                    .as_ref()
                    .map_or(sample.bytes, |(raw, _)| raw.as_slice()),
                (w, h),
                first,
                &limits,
            )?;
            // Borrowed sample slices already belong to the open document.
            let _assembled = if matches!(bytes, std::borrow::Cow::Owned(_)) {
                Some(settings.budget.as_ref().ok_or(BAD)?.retain(bytes.len())?)
            } else {
                None
            };
            if self.active.is_none() {
                self.active = Some(Active {
                    stream: Stream::open(plugin.clone(), settings, limits)?,
                    run_start,
                    format: *fmt,
                    flushed: false,
                });
            }
            self.active
                .as_mut()
                .ok_or(BAD)?
                .stream
                .push(&bytes, index)?;
            self.input += 1;
            self.debt[*fmt] += 1;
        }
    }
}

// One shared decode session per C track. An alias can continue draining
// delayed output after another handle or even the original context is freed.
pub(super) struct Playback {
    color: Lane,
    alpha: Option<Lane>,
    track: MixedTrack<'static>,
    // Drop all borrows before releasing the non-moving file allocation.
    _file: Arc<Vec<u8>>,
}

impl Playback {
    pub(super) unsafe fn select(
        t: &Track,
        id: u32,
        entry: u32,
        opts: *const Options,
    ) -> Result<Option<Self>, Error> {
        let Some(fmt) = format(entry.to_be_bytes()) else {
            return Ok(None);
        };
        // SAFETY: borrowed options follow the declared version.
        if unsafe { plugins::select_format(fmt as i32, opts) }.is_none() {
            if matches!(fmt, 1 | 4) && !crate::builtin_decoder(fmt as i32) {
                return Err(MISSING);
            }
            return Ok(None);
        }
        let file = t.data.clone().ok_or(END)?;
        // SAFETY: all fields referencing bytes are private, cannot outlive
        // this owner and drop before _file. The allocation never moves.
        let bytes = unsafe { std::slice::from_raw_parts(file.as_ptr(), file.len()) };
        let movie = SequenceMovie::parse_for_libheif(bytes).map_err(Failure::from)?;
        let track = match t.reader.as_ref().and_then(|r| r.coded.as_ref()) {
            Some(index) => index.timing_view(&movie, id),
            None => movie.plugin_media_track(id),
        }
        .map_err(Failure::from)?;
        // SAFETY: Lane copies the selection, never retaining options.
        let (color, alpha) = unsafe {
            (
                Lane::new(&movie, &track, t.reader.as_ref(), opts)?,
                track
                    .alpha_track()
                    .map(|a| Lane::new(&movie, a, t.reader.as_ref(), opts))
                    .transpose()?,
            )
        };
        // Select one execution path for all *used* descriptions, including
        // the alpha track, before handing any input to a delayed decoder.
        // A high-priority plugin covering only part of a mixed track must
        // not displace the integrated player halfway through playback.
        if !color.covers(&track)
            || alpha
                .as_ref()
                .zip(track.alpha_track())
                .is_some_and(|(lane, mask)| !lane.covers(mask))
        {
            // SAFETY: decoder_id exists from options version 4 onwards.
            if unsafe { !opts.is_null() && (*opts).version >= 4 && !(*opts).decoder_id.is_null() } {
                return Err(MISSING);
            }
            return Ok(None);
        }
        Ok(Some(Self {
            color,
            alpha,
            track,
            _file: file,
        }))
    }

    pub(super) fn discard(&mut self) {
        self.color.discard();
        if let Some(lane) = &mut self.alpha {
            lane.discard();
        }
    }

    pub(super) fn decode(
        &mut self,
        t: &Track,
        emitted: u32,
        once: bool,
        settings: &Settings,
    ) -> Result<(Image, Option<Image>, bool, profile::Frame), Error> {
        let index = t.position(emitted, self.track.frame_count(), once)?;
        let passes = t.read(|e| e.passes.unwrap_or(1));
        let passes = u64::from(if once { passes.min(1) } else { passes });
        let (mut image, user) =
            self.color
                .output(&self.track, u64::from(emitted), passes, settings, t.limits)?;
        let mask = if let Some(lane) = &mut self.alpha {
            let alpha = self.track.alpha_track().ok_or(BAD)?;
            let (mask, _) = lane.output(alpha, u64::from(emitted), passes, settings, t.limits)?;
            Some(mask.scale_mask(
                image.width,
                image.height,
                settings.budget.as_ref().ok_or(BAD)?,
            )?)
        } else {
            None
        };
        let duration = self.track.samples()[index].decode_duration;
        image.extra = t.read(|e| ImageExtra::from_sample(duration, e.samples.get(user)));
        let physical = self.track.frame_timing(index).ok_or(BAD)?.sample_index;
        let profile = profile::Frame::read(
            &self.track,
            physical,
            image.profiles.nclx,
            settings,
            t.limits,
        )?;
        image.profiles.nclx = profile.color.or(image.profiles.nclx);
        Ok((image, mask, self.track.is_premultiplied(), profile))
    }
}
