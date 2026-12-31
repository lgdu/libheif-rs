// SPDX-License-Identifier: LGPL-3.0-or-later
//! Small binding to the public libde265 1.x C API. No decoder internals or
//! codec-owned padding are exposed as Rust slices.
use crate::{
    DecodeError::{self, Codec, Invalid, Unsupported},
    aperture::Area,
};
use heif_core::{Nclx, PrimaryItem};
use heif_pixels::{Format, Output, PixelError, PlaneView, Planes};
use std::{
    ffi::{c_int, c_void},
    ptr::{self, NonNull},
    time::Instant,
};

pub(super) mod owned;
mod sequence;

type Context = *mut c_void;
type Picture = *const c_void;
unsafe extern "C" {
    fn de265_new_decoder() -> Context;
    fn de265_start_worker_threads(ctx: Context, threads: c_int) -> c_int;
    #[cfg(all(target_os = "emscripten", feature = "emscripten-fast"))]
    fn de265_set_parameter_bool(ctx: Context, param: c_int, value: c_int);
    fn de265_push_NAL(
        ctx: Context,
        data: *const c_void,
        len: c_int,
        pts: i64,
        user: *mut c_void,
    ) -> c_int;
    fn de265_flush_data(ctx: Context) -> c_int;
    fn de265_decode(ctx: Context, more: *mut c_int) -> c_int;
    fn de265_peek_next_picture(ctx: Context) -> Picture;
    fn de265_get_chroma_format(pic: Picture) -> c_int;
    fn de265_get_image_width(pic: Picture, channel: c_int) -> c_int;
    fn de265_get_image_height(pic: Picture, channel: c_int) -> c_int;
    fn de265_get_bits_per_pixel(pic: Picture, channel: c_int) -> c_int;
    fn de265_get_image_plane(pic: Picture, channel: c_int, stride: *mut c_int) -> *const u8;
    fn de265_get_image_colour_primaries(pic: Picture) -> c_int;
    fn de265_get_image_transfer_characteristics(pic: Picture) -> c_int;
    fn de265_get_image_matrix_coefficients(pic: Picture) -> c_int;
    fn de265_get_image_full_range_flag(pic: Picture) -> c_int;
    fn de265_release_next_picture(ctx: Context);
    fn de265_free_decoder(ctx: Context) -> c_int;
    fn de265_get_version() -> *const std::ffi::c_char;
}

pub fn version() -> &'static str {
    // SAFETY: libde265 returns a static NUL-terminated version string.
    unsafe { std::ffi::CStr::from_ptr(de265_get_version()) }
        .to_str()
        .unwrap_or("unknown")
}

#[repr(C)]
#[derive(Default)]
pub struct Timing {
    pub ns: u64,
    pub calls: u64,
}

// Surround only the native calls. NAL parsing, bounds checks and the
// lifetime of the borrowed picture remain inside the self-time measurement.
#[inline]
fn native<T>(timer: &mut Option<&mut Timing>, f: impl FnOnce() -> T) -> T {
    if let Some(stats) = timer {
        let start = Instant::now();
        let out = f();
        stats.ns += start.elapsed().as_nanos() as u64;
        stats.calls += 1;
        out
    } else {
        f()
    }
}

fn check(status: c_int) -> Result<(), DecodeError> {
    if status == 0 { Ok(()) } else { Err(Codec) }
}

pub struct Decoder<'a> {
    ctx: NonNull<c_void>,
    timer: Option<&'a mut Timing>,
}
impl Drop for Decoder<'_> {
    fn drop(&mut self) {
        // SAFETY: this is the unique owner. No plane outlives the callback.
        unsafe {
            native(&mut self.timer, || de265_free_decoder(self.ctx.as_ptr()));
        }
    }
}

// The picture must stay queued through validation, rendering and any
// user callback. Release it before freeing the context even on unwinding.
struct Queued<'pic, 'timer>(&'pic mut Decoder<'timer>);

impl Drop for Queued<'_, '_> {
    fn drop(&mut self) {
        let ctx = self.0.ctx.as_ptr();
        // SAFETY: constructed once after a non-null peek. The exclusive
        // decoder borrow prevents advancing the queue during consumption.
        unsafe { native(&mut self.0.timer, || de265_release_next_picture(ctx)) }
    }
}

impl<'a> Decoder<'a> {
    pub fn new(threads: u32, mut timer: Option<&'a mut Timing>) -> Result<Self, DecodeError> {
        // SAFETY: creation includes libde265 initialization. After the null
        // check, Drop releases the context even if starting workers fails.
        unsafe {
            let ctx = NonNull::new(native(&mut timer, || de265_new_decoder())).ok_or(Codec)?;
            let mut this = Self { ctx, timer };
            #[cfg(all(target_os = "emscripten", feature = "emscripten-fast"))]
            {
                // Match plugins/decoder_libde265.cc in the 1.23.7 Embind build.
                // Both switches are applied before submitting the first NAL.
                const DISABLE_DEBLOCKING: c_int = 7;
                const DISABLE_SAO: c_int = 8;
                de265_set_parameter_bool(ctx.as_ptr(), DISABLE_DEBLOCKING, 1);
                de265_set_parameter_bool(ctx.as_ptr(), DISABLE_SAO, 1);
            }
            // The single-thread Emscripten module has no worker pool. Even a
            // one-worker request starts a pthread in libde265. Zero workers
            // leaves all picture processing on this caller's thread.
            if threads > 0 && !cfg!(target_os = "emscripten") {
                check(native(&mut this.timer, || {
                    de265_start_worker_threads(ctx.as_ptr(), threads as c_int)
                }))?;
            }
            Ok(this)
        }
    }

    pub fn push(&mut self, nal: &[u8]) -> Result<(), DecodeError> {
        self.push_at(nal, 0)
    }

    pub fn push_at(&mut self, nal: &[u8], pts: i64) -> Result<(), DecodeError> {
        let len = c_int::try_from(nal.len()).map_err(|_| DecodeError::Limit)?;
        // SAFETY: push_NAL copies the supplied bytes before returning. The
        // native decoder holds no pointer into this slice after the call.
        unsafe {
            check(native(&mut self.timer, || {
                de265_push_NAL(
                    self.ctx.as_ptr(),
                    nal.as_ptr().cast(),
                    len,
                    pts,
                    ptr::null_mut(),
                )
            }))
        }
    }

    pub fn finish<T>(
        mut self,
        item: &PrimaryItem<'_>,
        area: Area,
        format: Format,
        consume: impl FnOnce(&Borrowed<'_, '_>) -> T,
    ) -> Result<T, DecodeError> {
        let ctx = self.ctx.as_ptr();
        // SAFETY: exclusively owned live context. peek keeps the first
        // picture queued, so it cannot be recycled during the borrow.
        let pic = unsafe {
            check(native(&mut self.timer, || de265_flush_data(ctx)))?;
            loop {
                let mut more = 0;
                check(native(&mut self.timer, || de265_decode(ctx, &mut more)))?;
                let pic = native(&mut self.timer, || de265_peek_next_picture(ctx));
                if !pic.is_null() {
                    break pic;
                }
                if more == 0 {
                    return Err(Codec);
                }
            }
        };
        let queued = Queued(&mut self);
        // SAFETY: pic is non-null and remains queued while picture is live.
        let picture = unsafe {
            queued
                .0
                .borrow_queued(pic, (item.width, item.height), item.color, area, format)
        }?;
        Ok(consume(&picture))
    }

    unsafe fn borrow_queued(
        &mut self,
        pic: Picture,
        size: (u32, u32),
        color: Option<Nclx>,
        area: Area,
        format: Format,
    ) -> Result<Borrowed<'_, 'a>, DecodeError> {
        let mut channels = [Channel::EMPTY; 3];
        let bytes_per_sample = format.bytes_per_sample();
        let timer = &mut self.timer;
        // SAFETY: the caller holds a queued picture. Query only the channels
        // present in the verified format. The out-stride argument is live.
        let signal = unsafe {
            if native(timer, || de265_get_chroma_format(pic)) != c_int::from(format.chroma_id()) {
                return Err(Invalid("decoded chroma format"));
            }
            for (i, channel) in channels[..format.plane_count()].iter_mut().enumerate() {
                let c = i as c_int;
                let (sx, sy) = if i == 0 {
                    (1, 1)
                } else {
                    (
                        format.chroma_divisor() as u32,
                        format.chroma_divisor_y() as u32,
                    )
                };
                let w = size.0.div_ceil(sx) as c_int;
                let h = size.1.div_ceil(sy) as c_int;
                if native(timer, || de265_get_bits_per_pixel(pic, c))
                    != c_int::from(format.bit_depth())
                {
                    return Err(Invalid("decoded plane bit depth"));
                }
                if native(timer, || de265_get_image_width(pic, c)) != w
                    || native(timer, || de265_get_image_height(pic, c)) != h
                {
                    return Err(Invalid("decoded plane dimensions"));
                }
                let mut stride = 0;
                let base = native(timer, || de265_get_image_plane(pic, c, &mut stride));
                if base.is_null()
                    || stride < w * bytes_per_sample as c_int
                    || (stride as isize).checked_mul(h as isize).is_none()
                {
                    return Err(Invalid("plane layout"));
                }
                // The aligned crop stays inside the checked plane. Strides
                // are in bytes even for the native u16 sample format.
                let stride = stride as usize;
                let offset = (area.top / sy) as usize * stride
                    + (area.left / sx) as usize * bytes_per_sample;
                *channel = Channel {
                    start: base.add(offset),
                    stride,
                    row_bytes: area.width.div_ceil(sx) as usize * bytes_per_sample,
                    rows: area.height.div_ceil(sy) as usize,
                };
            }
            Nclx {
                primaries: native(timer, || de265_get_image_colour_primaries(pic)) as u16,
                transfer: native(timer, || de265_get_image_transfer_characteristics(pic)) as u16,
                matrix: native(timer, || de265_get_image_matrix_coefficients(pic)) as u16,
                full_range: native(timer, || de265_get_image_full_range_flag(pic)) != 0,
            }
        };
        Ok(Borrowed {
            _decoder: self,
            channels,
            area,
            color: heif_pixels::source_color(color, signal),
            format,
        })
    }
}

#[derive(Clone, Copy)]
struct Channel {
    start: *const u8,
    stride: usize,
    row_bytes: usize,
    rows: usize,
}

impl Channel {
    // Missing chroma has no readable rows. Raw pointers do not implement
    // Default on the minimum supported Rust version.
    const EMPTY: Self = Self {
        start: ptr::null(),
        stride: 0,
        row_bytes: 0,
        rows: 0,
    };
}

pub(super) struct Borrowed<'pic, 'timer> {
    _decoder: &'pic Decoder<'timer>,
    channels: [Channel; 3],
    area: Area,
    color: Nclx,
    format: Format,
}

impl Borrowed<'_, '_> {
    pub(super) fn view(&self) -> PlaneView<'_> {
        PlaneView::new(
            self,
            self.area.width,
            self.area.height,
            self.color,
            self.format,
        )
    }

    pub(super) fn render(&self, planar: bool) -> Result<Output, DecodeError> {
        heif_pixels::render_format(
            self,
            self.area.width,
            self.area.height,
            self.color,
            planar,
            self.format,
        )
        .map_err(DecodeError::from)
    }
}

impl From<PixelError> for DecodeError {
    fn from(error: PixelError) -> Self {
        match error {
            PixelError::Limit => Self::Limit,
            PixelError::Layout => Invalid("plane layout"),
            PixelError::UnsupportedMatrix => Unsupported("color matrix"),
            PixelError::OutputTooSmall { required } => Self::OutputTooSmall { required },
        }
    }
}

impl Planes for Borrowed<'_, '_> {
    fn row(&self, plane: usize, row: usize) -> &[u8] {
        let channel = &self.channels[plane];
        assert!(row < channel.rows);
        // SAFETY: borrow_queued validated the visible spans of the picture,
        // which remains queued for the duration of this borrow. Unused
        // monochrome channels have zero rows and cannot reach this point.
        unsafe {
            std::slice::from_raw_parts(channel.start.add(row * channel.stride), channel.row_bytes)
        }
    }
}
