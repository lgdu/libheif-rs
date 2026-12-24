// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{Frame, Planes, Request, finish, visit};
use crate::{Av1Config, DecodeError, MAX_PIXELS, PlanarImage, av1_config};
use heif_core::AvifTrack;
use std::ffi::{c_int, c_void};
use std::ptr::NonNull;

unsafe extern "C" {
    fn heif_rs_sequence_open(threads: c_int, limit: u32) -> *mut c_void;
    fn heif_rs_sequence_close(ctx: *mut c_void);
    fn heif_rs_sequence_frame(
        ctx: *mut c_void,
        prefix: *const u8,
        prefix_size: usize,
        bytes: *const u8,
        size: usize,
        index: i64,
        visit: unsafe extern "C" fn(*mut c_void, *const Frame),
        state: *mut c_void,
    ) -> c_int;
}

/// An owned, native-depth frame. Divide `pts` and `duration` by the
/// track's `timescale` to convert media ticks to seconds.
#[derive(Debug)]
pub struct SequenceFrame {
    /// Zero-based sample number.
    pub index: usize,
    pub pts: u64,
    pub duration: u32,
    pub image: PlanarImage,
}

/// Sequential playback of a single opaque AV1 picture track.
///
/// The decoder borrows the file and retains AV1 references between calls.
/// Each temporal unit must yield one displayed picture. An error ends the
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
    expected: Av1Config,
    ctx: NonNull<c_void>,
    next_index: usize,
}

impl<'a> SequenceDecoder<'a> {
    /// Parse the track and open a single-threaded decoder.
    pub fn new(file: &'a [u8]) -> Result<Self, DecodeError> {
        Self::with_threads(file, 1)
    }

    /// Use 1 to 64 dav1d threads. Decode starts on the first call to `next`.
    pub fn with_threads(file: &'a [u8], threads: u32) -> Result<Self, DecodeError> {
        if !(1..=64).contains(&threads) {
            return Err(DecodeError::Invalid("thread count"));
        }
        let track = AvifTrack::parse(file).map_err(DecodeError::Container)?;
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
            track,
            expected,
            ctx,
            next_index: 0,
        })
    }

    /// The validated sample index and both clocks, available before decoding.
    pub fn track(&self) -> &AvifTrack<'a> {
        &self.track
    }

    fn decode(&mut self, index: usize) -> Result<SequenceFrame, DecodeError> {
        let sample = self.track.samples()[index];
        let prefix = if index == 0 {
            &self.track.av1_config[4..]
        } else {
            &[]
        };
        if prefix.len() + sample.bytes.len() > 256 << 20 {
            return Err(DecodeError::Limit);
        }
        let mut state: Request<CopyFrame, Result<PlanarImage, DecodeError>> = Request {
            width: self.track.width,
            height: self.track.height,
            color: self.track.color,
            expected: self.expected,
            consume: Some(copy_frame as CopyFrame),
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
                sample.bytes.as_ptr(),
                sample.bytes.len(),
                index as i64,
                visit::<CopyFrame, _>,
                std::ptr::from_mut(&mut state).cast(),
            )
        };
        if status == 4 {
            return Err(DecodeError::Unsupported("picture spanning samples"));
        }
        if status == 3 {
            return Err(DecodeError::Unsupported("multiple pictures in one sample"));
        }
        Ok(SequenceFrame {
            index,
            pts: sample.pts,
            duration: sample.duration,
            image: finish(state.result, status)??,
        })
    }
}

type CopyFrame = fn(Planes<'_>) -> Result<PlanarImage, DecodeError>;

fn copy_frame(planes: Planes<'_>) -> Result<PlanarImage, DecodeError> {
    Ok(planes.render(true)?.into_planar())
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
            self.next_index = index + 1;
        }
        Some(frame)
    }
}

impl std::iter::FusedIterator for SequenceDecoder<'_> {}

impl Drop for SequenceDecoder<'_> {
    fn drop(&mut self) {
        // SAFETY: exactly one owner, and no callback outlives decode().
        unsafe { heif_rs_sequence_close(self.ctx.as_ptr()) }
    }
}
