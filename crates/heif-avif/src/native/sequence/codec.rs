// SPDX-License-Identifier: LGPL-3.0-or-later
use super::super::{Frame, Planes, Request, finish, visit};
use crate::{Av1Config, DecodeError, MAX_PIXELS, PlanarImage, av1_config};
use heif_core::{AvifTrack, AvifTrackKind};
use std::ffi::{c_int, c_void};
use std::ptr::NonNull;

unsafe extern "C" {
    fn heif_rs_sequence_mono(
        bytes: *const u8,
        size: usize,
        width: u32,
        height: u32,
        profile: c_int,
        depth: c_int,
    ) -> c_int;
    fn heif_rs_sequence_open(threads: c_int, limit: u32, delay: c_int) -> *mut c_void;
    fn heif_rs_sequence_close(ctx: *mut c_void);
    fn dav1d_flush(ctx: *mut c_void);
    fn heif_rs_sequence_send(
        ctx: *mut c_void,
        prefix: *const u8,
        prefix_size: usize,
        bytes: *const u8,
        size: usize,
        index: i64,
    ) -> c_int;
    fn heif_rs_sequence_receive(
        ctx: *mut c_void,
        index: i64,
        restart: c_int,
        drain: c_int,
        last: c_int,
        visit: unsafe extern "C" fn(*mut c_void, *const Frame),
        state: *mut c_void,
    ) -> c_int;
}

#[path = "../../../../native/sequence_work.rs"]
mod work;

pub(super) struct Decoder {
    work: work::Work,
    expected: Av1Config,
    ctx: NonNull<c_void>,
    pub(super) start: usize,
    pub(super) pending: usize,
    delay: usize,
}

fn track_config(track: &AvifTrack<'_>, index: usize) -> Result<Av1Config, DecodeError> {
    let (width, height) = track
        .sample_dimensions(index)
        .ok_or(DecodeError::Invalid("sample dimensions"))?;
    let entry = track
        .sample_entry(index)
        .ok_or(DecodeError::Invalid("sample entry"))?;
    // libheif 1.23.7 refreshes a provisional av1C for each input. If the
    // final frame has no sequence header, a monochrome track can retain
    // subsampling 0/0 and position 2. Recover only its exact Alpha pattern.
    if let (AvifTrackKind::Alpha { .. }, &[0x81, profile_level, flags @ (0x12 | 0x52 | 0x72), 0]) =
        (track.kind, entry.av1_config)
    {
        if matches!(profile_level & 31, 13 | 17 | 31) {
            let config = av1_config(&[0x81, profile_level, (flags & 0xf0) | 0x0c, 0], None)?;
            let (_, bytes) = track.decoder_input(index).map_err(DecodeError::Container)?;
            // SAFETY: dav1d parses the borrowed first temporal unit synchronously.
            let confirmed = unsafe {
                heif_rs_sequence_mono(
                    bytes.as_ptr(),
                    bytes.len(),
                    width,
                    height,
                    config.profile.into(),
                    config.format.bit_depth().into(),
                )
            };
            if confirmed != 0 {
                return Ok(config);
            }
        }
    }
    av1_config(entry.av1_config, None)
}

impl Decoder {
    pub(super) fn new(
        track: &AvifTrack<'_>,
        threads: u32,
        delay: u32,
    ) -> Result<Self, DecodeError> {
        let limit = track
            .width
            .checked_mul(track.height)
            .filter(|&pixels| (1..=MAX_PIXELS).contains(&pixels))
            .ok_or(DecodeError::Limit)?;
        let expected = track_config(track, 0)?;
        // SAFETY: all settings are bounded. A successful call transfers
        // exclusive ownership of one dav1d context to this decoder.
        let ctx =
            NonNull::new(unsafe { heif_rs_sequence_open(threads as c_int, limit, delay as c_int) })
                .ok_or(DecodeError::Codec)?;
        Ok(Self {
            expected,
            ctx,
            start: 0,
            pending: 0,
            work: work::Work::default(),
            delay: delay as usize,
        })
    }

    pub(super) fn rewind(&mut self, start: usize) {
        // SAFETY: an exclusive live context, outside a picture callback.
        unsafe { dav1d_flush(self.ctx.as_ptr()) }
        self.start = start;
        self.pending = 0;
        self.work = work::Work::default();
    }

    pub(super) fn decode(
        &mut self,
        track: &AvifTrack<'_>,
        index: usize,
        end: usize,
    ) -> Result<PlanarImage, DecodeError> {
        self.read(track, index, end, |planes| {
            Ok(planes.render(true)?.into_planar())
        })?
    }

    // A ctts map may move the requested sample before one already output
    // by dav1d. Replay the compressed dependency prefix rather than retaining
    // an unbounded queue of full-size pictures. Never cross a configuration.
    pub(super) fn at_physical(
        &mut self,
        track: &AvifTrack<'_>,
        target: usize,
    ) -> Result<PlanarImage, DecodeError> {
        let first = track
            .description_range(target)
            .ok_or(DecodeError::Invalid("sample index"))?
            .start;
        let mut upper = target + 1;
        for attempt in 0..=3 {
            let start = if attempt == 3 {
                first
            } else {
                (first..upper)
                    .rev()
                    .find(|&i| track.samples()[i].is_sync)
                    .unwrap_or(first)
            };
            self.rewind(start);
            let result = (|| {
                for i in start..target {
                    self.read(track, i, target + 1, |_| ())?;
                }
                self.decode(track, target, target + 1)
            })();
            match result {
                Ok(img) => return Ok(img),
                Err(e)
                    if start == first
                        || matches!(
                            e,
                            DecodeError::Limit
                                | DecodeError::Container(heif_core::ItemError::Limit)
                        ) =>
                {
                    return Err(e);
                }
                Err(_) => upper = start,
            }
        }
        unreachable!("last attempt starts at the description boundary")
    }

    fn send(&self, track: &AvifTrack<'_>, index: usize) -> Result<bool, DecodeError> {
        let (prefix, bytes) = if index == self.start {
            track.sync_decoder_input(index)
        } else {
            track.decoder_input(index)
        }
        .map_err(DecodeError::Container)?;
        // SAFETY: the context is exclusively borrowed and the bridge copies
        // the slices into a dav1d-owned packet before returning.
        match unsafe {
            heif_rs_sequence_send(
                self.ctx.as_ptr(),
                prefix.as_ptr(),
                prefix.len(),
                bytes.as_ptr(),
                bytes.len(),
                index as i64,
            )
        } {
            0 => Ok(true),
            1 => Ok(false),
            _ => Err(DecodeError::Codec),
        }
    }

    pub(super) fn read<T>(
        &mut self,
        track: &AvifTrack<'_>,
        index: usize,
        end: usize,
        consume: fn(Planes<'_>) -> T,
    ) -> Result<T, DecodeError> {
        let range = track
            .description_range(index)
            .ok_or(DecodeError::Invalid("sample index"))?;
        let end = end.min(range.end);
        if index == range.start && index != self.start {
            self.rewind(index);
        }
        if index == self.start {
            self.expected = track_config(track, range.start)?;
        }
        let (width, height) = track
            .sample_dimensions(index)
            .ok_or(DecodeError::Invalid("sample dimensions"))?;
        let mut state: Request<_, T> = Request {
            width,
            height,
            color: if matches!(track.kind, AvifTrackKind::Alpha { .. }) {
                None
            } else {
                track.sample_color(index)
            },
            expected: self.expected,
            consume: Some(consume),
            result: Ok(Err(DecodeError::Codec)),
        };
        // dav1d may retain compressed OBUs in addition to the frame
        // workers. A blocked send followed by EAGAIN from get_picture
        // can still have consumed those OBUs. Retry that input once,
        // without entering drain mode in the middle of the stream.
        let mut blocked = false;
        let status = loop {
            let next = index + self.pending;
            if next < end {
                if self.pending > self.delay {
                    break 5;
                }
                self.work.check()?;
                let sent = self.send(track, next)?;
                if sent {
                    self.work.submitted();
                }
                if blocked && !sent {
                    return Err(DecodeError::Codec);
                }
                blocked = !sent;
                self.pending += usize::from(sent);
            }
            let drain = self.delay == 1 || index + self.pending == end;
            // SAFETY: the bridge visits at most once, synchronously, and
            // never retains Rust pointers. A retry has not visited at all.
            let status = unsafe {
                heif_rs_sequence_receive(
                    self.ctx.as_ptr(),
                    index as i64,
                    c_int::from(index == self.start && index != 0),
                    c_int::from(drain),
                    c_int::from(self.delay == 1 || index + 1 == end),
                    visit::<fn(Planes<'_>) -> T, T>,
                    std::ptr::from_mut(&mut state).cast(),
                )
            };
            if status != 5 || drain {
                break status;
            }
        };
        if status == 0 {
            self.work.received();
            self.pending = self.pending.checked_sub(1).ok_or(DecodeError::Codec)?;
        }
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

impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: exactly one owner, and no callback outlives decode().
        unsafe { heif_rs_sequence_close(self.ctx.as_ptr()) }
    }
}
