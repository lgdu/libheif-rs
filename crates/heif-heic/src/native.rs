// SPDX-License-Identifier: LGPL-3.0-or-later
//! Small binding to the public libde265 1.x C API. No decoder internals or
//! codec-owned padding are exposed as Rust slices.
use crate::{
    DecodeError::{self, Codec, Invalid, Unsupported},
    aperture::Area,
};
use heif_core::{Nclx, PrimaryItem};
use heif_pixels::{Format, Output, PixelError, Planes};
use std::{
    ffi::{c_int, c_void},
    ptr::{self, NonNull},
    time::Instant,
};

type Context = *mut c_void;
type Picture = *const c_void;
unsafe extern "C" {
    fn de265_new_decoder() -> Context;
    fn de265_start_worker_threads(ctx: Context, threads: c_int) -> c_int;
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
    #[cfg(feature = "bench")]
    fn de265_get_version() -> *const std::ffi::c_char;
}

#[cfg(feature = "bench")]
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
        // SAFETY: this is the unique owner. No plane outlives conversion.
        unsafe {
            native(&mut self.timer, || de265_free_decoder(self.ctx.as_ptr()));
        }
    }
}

impl<'a> Decoder<'a> {
    pub fn new(threads: u32, mut timer: Option<&'a mut Timing>) -> Result<Self, DecodeError> {
        // SAFETY: creation includes libde265 initialization. After the null
        // check, Drop releases the context even if starting workers fails.
        unsafe {
            let ctx = NonNull::new(native(&mut timer, || de265_new_decoder())).ok_or(Codec)?;
            let mut this = Self { ctx, timer };
            check(native(&mut this.timer, || {
                de265_start_worker_threads(ctx.as_ptr(), threads as c_int)
            }))?;
            Ok(this)
        }
    }

    pub fn push(&mut self, nal: &[u8]) -> Result<(), DecodeError> {
        let len = c_int::try_from(nal.len()).map_err(|_| DecodeError::Limit)?;
        // SAFETY: push_NAL copies the supplied bytes before returning. The
        // native decoder holds no pointer into this slice after the call.
        unsafe {
            check(native(&mut self.timer, || {
                de265_push_NAL(
                    self.ctx.as_ptr(),
                    nal.as_ptr().cast(),
                    len,
                    0,
                    ptr::null_mut(),
                )
            }))
        }
    }

    pub fn finish(
        &mut self,
        item: &PrimaryItem<'_>,
        area: Area,
        planar: bool,
        format: Format,
    ) -> Result<Output, DecodeError> {
        let ctx = self.ctx.as_ptr();
        // SAFETY: exclusively owned live context. peek keeps the first
        // picture queued, so it cannot be recycled during conversion.
        unsafe {
            check(native(&mut self.timer, || de265_flush_data(ctx)))?;
            loop {
                let mut more = 0;
                check(native(&mut self.timer, || de265_decode(ctx, &mut more)))?;
                let pic = native(&mut self.timer, || de265_peek_next_picture(ctx));
                if !pic.is_null() {
                    let result = self.render(pic, item, area, planar, format);
                    native(&mut self.timer, || de265_release_next_picture(ctx));
                    return result;
                }
                if more == 0 {
                    return Err(Codec);
                }
            }
        }
    }

    unsafe fn render(
        &mut self,
        pic: Picture,
        item: &PrimaryItem<'_>,
        area: Area,
        planar: bool,
        format: Format,
    ) -> Result<Output, DecodeError> {
        let mut channels = [ptr::null(); 3];
        let mut strides = [0usize; 3];
        let bytes_per_sample = format.bytes_per_sample();
        let timer = &mut self.timer;
        // SAFETY: finish holds a queued picture. All channel indices are
        // valid after checking I420, and the out-stride arguments are live.
        let signal = unsafe {
            if native(timer, || de265_get_chroma_format(pic)) != 1 {
                return Err(Unsupported("chroma format"));
            }
            for i in 0..3 {
                let c = i as c_int;
                let scale = if i == 0 { 1 } else { 2 };
                let w = item.width.div_ceil(scale) as c_int;
                let h = item.height.div_ceil(scale) as c_int;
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
                channels[i] = native(timer, || de265_get_image_plane(pic, c, &mut stride));
                if channels[i].is_null()
                    || stride < w * bytes_per_sample as c_int
                    || (stride as isize).checked_mul(h as isize).is_none()
                {
                    return Err(Invalid("plane layout"));
                }
                strides[i] = stride as usize;
            }
            Nclx {
                primaries: native(timer, || de265_get_image_colour_primaries(pic)) as u16,
                transfer: native(timer, || de265_get_image_transfer_characteristics(pic)) as u16,
                matrix: native(timer, || de265_get_image_matrix_coefficients(pic)) as u16,
                full_range: native(timer, || de265_get_image_full_range_flag(pic)) != 0,
            }
        };
        let planes = Borrowed {
            _decoder: self,
            channels,
            strides,
            area,
            bytes_per_sample,
        };
        let color = heif_pixels::source_color(item.color, signal);
        heif_pixels::render_format(&planes, area.width, area.height, color, planar, format).map_err(
            |e| match e {
                PixelError::Limit => DecodeError::Limit,
                PixelError::Layout => Invalid("plane layout"),
                PixelError::UnsupportedMatrix => Unsupported("color matrix"),
            },
        )
    }
}

struct Borrowed<'pic, 'timer> {
    _decoder: &'pic Decoder<'timer>,
    channels: [*const u8; 3],
    strides: [usize; 3],
    area: Area,
    bytes_per_sample: usize,
}

impl Planes for Borrowed<'_, '_> {
    fn row(&self, plane: usize, row: usize) -> &[u8] {
        let scale = if plane == 0 { 1 } else { 2 };
        let width = self.area.width.div_ceil(scale) as usize * self.bytes_per_sample;
        assert!(row < self.area.height.div_ceil(scale) as usize);
        // libde265 reports byte strides for both 8-bit and native u16 rows.
        let offset = (row + (self.area.top / scale) as usize) * self.strides[plane]
            + (self.area.left / scale) as usize * self.bytes_per_sample;
        // SAFETY: Area has an even origin and stays inside ispe. render
        // validated every stride and dimension and borrows the decoder
        // until the last row is consumed. Padding never enters the slice.
        unsafe { std::slice::from_raw_parts(self.channels[plane].add(offset), width) }
    }
}
