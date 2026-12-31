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
    ctx: Option<NonNull<c_void>>,
    #[cfg(heif_alt)]
    other: Option<crate::backend::Decoder>,
    #[cfg(heif_alt)]
    threads: u32,
    #[cfg(heif_alt)]
    backend: crate::DecoderBackend,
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
            let confirmed = track
                .with_decoder_input(index, false, |_, bytes| {
                    // SAFETY: dav1d parses the borrowed first temporal unit synchronously.
                    unsafe {
                        heif_rs_sequence_mono(
                            bytes.as_ptr(),
                            bytes.len(),
                            width,
                            height,
                            config.profile.into(),
                            config.format.bit_depth().into(),
                        )
                    }
                })
                .map_err(DecodeError::Container)?;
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
        backend: crate::DecoderBackend,
    ) -> Result<Self, DecodeError> {
        if cfg!(target_os = "emscripten") {
            return Err(DecodeError::Unsupported("dav1d not linked"));
        }
        let limit = track
            .width
            .checked_mul(track.height)
            .filter(|&pixels| (1..=MAX_PIXELS).contains(&pixels))
            .ok_or(DecodeError::Limit)?;
        let expected = track_config(track, 0)?;
        let ctx = if backend == crate::backend::DEFAULT {
            // SAFETY: all settings are bounded. A successful call transfers
            // exclusive ownership of one dav1d context to this decoder.
            Some(
                NonNull::new(unsafe {
                    heif_rs_sequence_open(threads as c_int, limit, delay as c_int)
                })
                .ok_or(DecodeError::Codec)?,
            )
        } else {
            None
        };
        Ok(Self {
            expected,
            ctx,
            #[cfg(heif_alt)]
            other: None,
            #[cfg(heif_alt)]
            threads: threads.max(1),
            #[cfg(heif_alt)]
            backend,
            start: 0,
            pending: 0,
            work: work::Work::default(),
            delay: delay as usize,
        })
    }

    pub(super) fn rewind(&mut self, start: usize) {
        if let Some(ctx) = self.ctx {
            // SAFETY: an exclusive live context, outside a picture callback.
            unsafe { dav1d_flush(ctx.as_ptr()) }
        }
        #[cfg(heif_alt)]
        {
            self.other = None;
        }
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
        if matches!(track.kind, AvifTrackKind::Alpha { .. }) {
            // read() still checks the actual decoded format against av1C.
            // Keep just coverage, without copying chroma or remapping range.
            self.read(track, index, end, |planes| Ok(planes.luma().to_planar()?))?
        } else {
            self.read(track, index, end, |planes| Ok(planes.to_planar()?))?
        }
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
        let status = track
            .with_decoder_input(index, index == self.start, |prefix, bytes| {
                // SAFETY: the context is exclusively borrowed and the bridge copies
                // the slices into a dav1d-owned packet before returning.
                unsafe {
                    heif_rs_sequence_send(
                        self.ctx.unwrap().as_ptr(),
                        prefix.as_ptr(),
                        prefix.len(),
                        bytes.as_ptr(),
                        bytes.len(),
                        index as i64,
                    )
                }
            })
            .map_err(DecodeError::Container)?;
        match status {
            0 => Ok(true),
            1 => Ok(false),
            _ => Err(DecodeError::Codec),
        }
    }

    #[cfg(heif_alt)]
    fn read_alternative<T>(
        &mut self,
        track: &AvifTrack<'_>,
        index: usize,
        end: usize,
        consume: fn(crate::PlaneView<'_>) -> T,
    ) -> Result<T, DecodeError> {
        if self.other.is_none() {
            self.other = Some(crate::backend::Decoder::new(
                self.backend,
                self.threads,
                track
                    .width
                    .checked_mul(track.height)
                    .ok_or(DecodeError::Limit)?,
            )?);
        }
        let decoder = self.other.as_mut().unwrap();
        let size = track
            .sample_dimensions(index)
            .ok_or(DecodeError::Invalid("sample dimensions"))?;
        let color = if matches!(track.kind, AvifTrackKind::Alpha { .. }) {
            None
        } else {
            track.sample_color(index)
        };
        loop {
            if let Some(frame) = decoder.receive()? {
                if frame.index()? != index {
                    return Err(DecodeError::Invalid("AV1 output sample order"));
                }
                if index == self.start && !frame.key() {
                    return Err(DecodeError::Unsupported("non-key sync sample"));
                }
                let result = consume(frame.view(size, self.expected.format, color)?);
                self.pending = self
                    .pending
                    .checked_sub(1)
                    .ok_or(DecodeError::Invalid("unexpected AV1 output"))?;
                self.work.received();
                if index + 1 == end {
                    if self.pending != 0 || decoder.receive()?.is_some() {
                        return Err(DecodeError::Invalid("extra AV1 output picture"));
                    }
                    if !decoder.is_draining() {
                        decoder.drain()?;
                        if decoder.receive()?.is_some() {
                            return Err(DecodeError::Invalid("extra AV1 output picture"));
                        }
                    }
                }
                return Ok(result);
            }
            if decoder.is_draining() {
                return Err(DecodeError::Invalid(match track.kind {
                    AvifTrackKind::Picture => "missing color picture",
                    AvifTrackKind::Alpha { .. } => "missing alpha picture",
                    AvifTrackKind::Depth { .. } => "missing depth picture",
                }));
            }
            let next = index + self.pending;
            if next == end {
                decoder.drain()?;
                continue;
            }
            if next > end || self.pending >= 32 {
                return Err(DecodeError::Limit);
            }
            self.work.check()?;
            track
                .with_decoder_input(
                    next,
                    next == self.start,
                    |prefix, bytes| -> Result<(), DecodeError> {
                        let mut packet = Vec::new();
                        let data = if prefix.is_empty() {
                            bytes
                        } else {
                            let len = prefix
                                .len()
                                .checked_add(bytes.len())
                                .filter(|n| *n <= 256 << 20)
                                .ok_or(DecodeError::Limit)?;
                            packet
                                .try_reserve_exact(len)
                                .map_err(|_| DecodeError::Limit)?;
                            packet.extend_from_slice(prefix);
                            packet.extend_from_slice(bytes);
                            &packet
                        };
                        decoder.send_av1(data, next, self.expected)?;
                        Ok(())
                    },
                )
                .map_err(DecodeError::Container)??;
            self.pending += 1;
            self.work.submitted()?;
        }
    }

    pub(super) fn read<T>(
        &mut self,
        track: &AvifTrack<'_>,
        index: usize,
        end: usize,
        consume: fn(crate::PlaneView<'_>) -> T,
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
        #[cfg(heif_alt)]
        if self.ctx.is_none() {
            return self.read_alternative(track, index, end, consume);
        }
        self.read_dav1d(track, index, end, |pic| consume(pic.view()))
    }

    fn read_dav1d<T, F: FnOnce(Planes<'_>) -> T>(
        &mut self,
        track: &AvifTrack<'_>,
        index: usize,
        end: usize,
        consume: F,
    ) -> Result<T, DecodeError> {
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
                    self.work.submitted()?;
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
                    self.ctx.unwrap().as_ptr(),
                    index as i64,
                    c_int::from(index == self.start && index != 0),
                    c_int::from(drain),
                    c_int::from(self.delay == 1 || index + 1 == end),
                    visit::<F, T>,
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
        // A browser context can own an empty sequence cursor, never a dav1d allocation.
        if cfg!(target_os = "emscripten") {
            debug_assert!(self.ctx.is_none());
            return;
        }
        if let Some(ctx) = self.ctx {
            // SAFETY: exactly one owner, and no callback outlives decode().
            unsafe { heif_rs_sequence_close(ctx.as_ptr()) }
        }
    }
}
