// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{
    Error, Failure, NULL,
    context::Handle,
    error, guarded,
    options::{Options, codec_threads},
};
use std::ffi::c_int;
use std::ptr;

const RGB: c_int = 1;
const INTERLEAVED: c_int = 10;
const RGB8: c_int = 10;
const RGBA8: c_int = 11;

struct Image {
    pixels: Vec<u8>,
    width: i32,
    height: i32,
    stride: i32,
    alpha: bool,
    premultiplied: bool,
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_decode_image(
    handle: *const Handle,
    out: *mut *mut Image,
    colorspace: c_int,
    chroma: c_int,
    options: *const Options,
) -> Error {
    guarded(|| {
        if out.is_null() {
            return Err(NULL);
        }
        // SAFETY: caller owns the writable result slot.
        unsafe { out.write(ptr::null_mut()) };
        // SAFETY: the caller retains the handle and its input through this call.
        let h = unsafe { handle.as_ref() }.ok_or(NULL)?;
        if colorspace != RGB || !matches!(chroma, RGB8 | RGBA8) {
            return Err(error(
                4,
                3003,
                c"Only interleaved RGB8 and RGBA8 are supported",
            ));
        }
        // SAFETY: options must be null or valid through its declared version.
        let threads = unsafe { codec_threads(options) }?;
        let alpha = chroma == RGBA8;
        let width = i32::try_from(h.info.width).map_err(|_| Failure::Limit)?;
        let height = i32::try_from(h.info.height).map_err(|_| Failure::Limit)?;
        let stride = width
            .checked_mul(if alpha { 4 } else { 3 })
            .ok_or(Failure::Limit)?;
        let pixels = h.rgb(alpha, threads)?;
        let img = Image {
            pixels,
            width,
            height,
            stride,
            alpha,
            premultiplied: alpha && h.info.premultiplied,
        };
        // SAFETY: publish one independent, fully initialized image on success.
        unsafe { out.write(Box::into_raw(Box::new(img))) };
        Ok(())
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_image_release(image: *const Image) {
    if !image.is_null() {
        // SAFETY: each successful decode transfers exactly one box.
        drop(unsafe { Box::from_raw(image.cast_mut()) });
    }
}

macro_rules! property {
    ($name:ident,$arg:ident,$expr:expr) => {
        #[unsafe(no_mangle)]
        unsafe extern "C" fn $name(image: *const Image) -> c_int {
            // SAFETY: a non-null image is live through this query.
            unsafe { image.as_ref() }.map_or(-1, |$arg| $expr)
        }
    };
}
property!(heif_image_get_primary_width, i, i.width);
property!(heif_image_get_primary_height, i, i.height);
property!(
    heif_image_get_chroma_format,
    i,
    if i.alpha { RGBA8 } else { RGB8 }
);
property!(heif_image_get_colorspace, _i, RGB);
property!(
    heif_image_is_premultiplied_alpha,
    i,
    i32::from(i.premultiplied)
);

#[unsafe(no_mangle)]
extern "C" fn heif_image_has_channel(image: *const Image, channel: c_int) -> c_int {
    i32::from(!image.is_null() && channel == INTERLEAVED)
}

macro_rules! channel {
    ($name:ident,$arg:ident,$expr:expr) => {
        #[unsafe(no_mangle)]
        unsafe extern "C" fn $name(image: *const Image, channel: c_int) -> c_int {
            if channel != INTERLEAVED {
                return -1;
            }
            // SAFETY: a non-null image is live through this query.
            unsafe { image.as_ref() }.map_or(-1, |$arg| $expr)
        }
    };
}
channel!(heif_image_get_width, i, i.width);
channel!(heif_image_get_height, i, i.height);
channel!(
    heif_image_get_bits_per_pixel,
    i,
    if i.alpha { 32 } else { 24 }
);
channel!(heif_image_get_bits_per_pixel_range, _i, 8);

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_image_get_plane_readonly(
    image: *const Image,
    channel: c_int,
    stride: *mut c_int,
) -> *const u8 {
    if stride.is_null() {
        return ptr::null();
    }
    // SAFETY: caller retains image and supplies separate writable stride storage.
    let Some(img) = unsafe { image.as_ref() }.filter(|_| channel == INTERLEAVED) else {
        // SAFETY: stride is non-null and points to a caller-owned int.
        unsafe { stride.write(0) };
        return ptr::null();
    };
    // SAFETY: initialized image stride always fits in an int.
    unsafe { stride.write(img.stride) };
    img.pixels.as_ptr()
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_image_get_plane_readonly2(
    image: *const Image,
    channel: c_int,
    stride: *mut usize,
) -> *const u8 {
    if stride.is_null() {
        return ptr::null();
    }
    let mut n = 0;
    // SAFETY: same image contract. n has the type expected by the legacy API.
    let p = unsafe { heif_image_get_plane_readonly(image, channel, &mut n) };
    // SAFETY: caller provides writable size_t storage.
    unsafe { stride.write(n as usize) };
    p
}
