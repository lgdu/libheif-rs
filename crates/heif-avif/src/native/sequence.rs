// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{Frame, Planes, Request, finish, visit};
use crate::{Av1Config, DecodeError, MAX_PIXELS, PlanarImage, av1_config};
use heif_core::{AvifTrack, AvifTrackKind, SequencePlays};
use std::ffi::{c_int, c_void};
use std::ptr::NonNull;

mod seek;
pub use seek::SequenceCursor;

unsafe extern "C" {
    fn heif_rs_sequence_open(threads: c_int, limit: u32) -> *mut c_void;
    fn heif_rs_sequence_close(ctx: *mut c_void);
    fn dav1d_flush(ctx: *mut c_void);
    fn heif_rs_sequence_frame(
        ctx: *mut c_void,
        prefix: *const u8,
        prefix_size: usize,
        bytes: *const u8,
        size: usize,
        index: i64,
        restart: c_int,
        visit: unsafe extern "C" fn(*mut c_void, *const Frame),
        state: *mut c_void,
    ) -> c_int;
}

/// An owned, native-depth frame. Divide `pts` and `duration` by the
/// track's `timescale` to convert media ticks to seconds.
#[derive(Debug)]
pub struct SequenceFrame {
    /// Zero-based playback pass. PTS is cumulative across passes.
    pub play_index: u32,
    /// Zero-based sample number within this pass.
    pub index: usize,
    pub pts: u64,
    pub duration: u32,
    pub image: PlanarImage,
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
/// let scale = decoder.track().timescale;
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
}

impl<'a> SequenceDecoder<'a> {
    /// Decode one media pass with one thread.
    pub fn new(file: &'a [u8]) -> Result<Self, DecodeError> {
        Self::with_threads(file, 1)
    }

    /// Decode one media pass with 1 to 64 dav1d threads.
    pub fn with_threads(file: &'a [u8], threads: u32) -> Result<Self, DecodeError> {
        Self::with_playback(file, threads, 1)
    }

    /// Honor full-length repeat edits up to a positive limit including the
    /// first pass. A non-looping track still plays only once. No pass is
    /// cached. All AV1 references are reset before the next pass.
    pub fn with_playback(
        file: &'a [u8],
        threads: u32,
        max_plays: u32,
    ) -> Result<Self, DecodeError> {
        if !(1..=64).contains(&threads) {
            return Err(DecodeError::Invalid("thread count"));
        }
        if max_plays == 0 {
            return Err(DecodeError::Invalid("playback limit"));
        }
        let track = AvifTrack::parse(file).map_err(DecodeError::Container)?;
        let passes = match track.plays {
            SequencePlays::Infinite => max_plays,
            SequencePlays::Finite(n) => n.min(u64::from(max_plays)) as u32,
        };
        track
            .duration
            .checked_mul(u64::from(passes))
            .ok_or(DecodeError::Limit)?;
        // Decode tracks sequentially. The auxiliary contexts never start
        // their own worker pools and retain only their own AV1 references.
        let color = Decoder::new(&track, threads)?;
        let alpha = track
            .alpha_track()
            .map(|t| Decoder::new(t, 1))
            .transpose()?;
        let depth = track
            .depth_track()
            .map(|t| Decoder::new(t, 1))
            .transpose()?;
        Ok(Self {
            track,
            color,
            alpha,
            depth,
            play_index: 0,
            passes,
            next_index: 0,
        })
    }

    /// The validated sample index and both clocks, available before decoding.
    pub fn track(&self) -> &AvifTrack<'a> {
        &self.track
    }

    fn rewind(&mut self) {
        self.color.rewind();
        for decoder in [&mut self.alpha, &mut self.depth].into_iter().flatten() {
            decoder.rewind();
        }
    }

    fn decode(&mut self, index: usize) -> Result<SequenceFrame, DecodeError> {
        let sample = self.track.samples()[index];
        let image = self.color.decode(&self.track, index)?;
        let alpha = self
            .alpha
            .as_mut()
            .zip(self.track.alpha_track())
            .map(|(ctx, track)| ctx.decode(track, index))
            .transpose()?;
        let depth = self
            .depth
            .as_mut()
            .zip(self.track.depth_track())
            .map(|(ctx, track)| ctx.decode(track, index))
            .transpose()?;
        Ok(SequenceFrame {
            play_index: self.play_index,
            index,
            pts: u64::from(self.play_index) * self.track.duration + sample.pts,
            duration: sample.duration,
            image,
            alpha,
            depth,
        })
    }
}

struct Decoder {
    expected: Av1Config,
    ctx: NonNull<c_void>,
    fresh: bool,
}

impl Decoder {
    fn new(track: &AvifTrack<'_>, threads: u32) -> Result<Self, DecodeError> {
        let expected = av1_config(track.av1_config, None)?;
        let limit = track
            .width
            .checked_mul(track.height)
            .filter(|&pixels| (1..=MAX_PIXELS).contains(&pixels))
            .ok_or(DecodeError::Limit)?;
        // SAFETY: both settings are bounded. A successful call transfers
        // exclusive ownership of one dav1d context to this decoder.
        let ctx = NonNull::new(unsafe { heif_rs_sequence_open(threads as c_int, limit) })
            .ok_or(DecodeError::Codec)?;
        Ok(Self {
            expected,
            ctx,
            fresh: true,
        })
    }

    fn rewind(&mut self) {
        // SAFETY: an exclusive live context, outside a picture callback.
        unsafe { dav1d_flush(self.ctx.as_ptr()) }
        self.fresh = true;
    }

    fn decode(&mut self, track: &AvifTrack<'_>, index: usize) -> Result<PlanarImage, DecodeError> {
        self.read(track, index, |planes| {
            Ok(planes.render(true)?.into_planar())
        })?
    }

    fn read<T>(
        &mut self,
        track: &AvifTrack<'_>,
        index: usize,
        consume: fn(Planes<'_>) -> T,
    ) -> Result<T, DecodeError> {
        let restart = self.fresh && index != 0;
        let (prefix, bytes) = if restart {
            track.sync_decoder_input(index)
        } else {
            track.decoder_input(index)
        }
        .map_err(DecodeError::Container)?;
        self.fresh = false;
        let mut state: Request<_, T> = Request {
            width: track.width,
            height: track.height,
            color: if matches!(track.kind, AvifTrackKind::Alpha { .. }) {
                None
            } else {
                track.color
            },
            expected: self.expected,
            consume: Some(consume),
            result: Ok(Err(DecodeError::Codec)),
        };
        // SAFETY: the context is exclusively borrowed. The bridge copies
        // input, visits the picture synchronously at most once, and never
        // retains the request or any Rust pointers after returning.
        let status = unsafe {
            heif_rs_sequence_frame(
                self.ctx.as_ptr(),
                prefix.as_ptr(),
                prefix.len(),
                bytes.as_ptr(),
                bytes.len(),
                index as i64,
                c_int::from(restart),
                visit::<fn(Planes<'_>) -> T, T>,
                std::ptr::from_mut(&mut state).cast(),
            )
        };
        if status == 6 {
            return Err(DecodeError::Unsupported("non-key sync sample"));
        }
        if status == 5 {
            return Err(DecodeError::Invalid(match track.kind {
                AvifTrackKind::Picture => "missing color picture",
                AvifTrackKind::Alpha { .. } => "missing alpha picture",
                AvifTrackKind::Depth { .. } => "missing depth picture",
            }));
        }
        if status == 4 {
            return Err(DecodeError::Unsupported("picture spanning samples"));
        }
        if status == 3 {
            return Err(DecodeError::Unsupported("multiple pictures in one sample"));
        }
        finish(state.result, status)
    }
}

impl Iterator for SequenceDecoder<'_> {
    type Item = Result<SequenceFrame, DecodeError>;

    fn next(&mut self) -> Option<Self::Item> {
        let index = self.next_index;
        let len = self.track.samples().len();
        if index == len {
            return None;
        }
        // Never retry a partially consumed packet, even after an unwind.
        self.next_index = len;
        let frame = self.decode(index);
        if frame.is_ok() {
            if index + 1 == len && self.play_index + 1 < self.passes {
                self.rewind();
                self.play_index += 1;
                self.next_index = 0;
            } else {
                self.next_index = index + 1;
            }
        }
        Some(frame)
    }
}

impl std::iter::FusedIterator for SequenceDecoder<'_> {}

impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: exactly one owner, and no callback outlives decode().
        unsafe { heif_rs_sequence_close(self.ctx.as_ptr()) }
    }
}
