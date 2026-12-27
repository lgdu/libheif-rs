// SPDX-License-Identifier: LGPL-3.0-or-later
//! Independent client of the public 1.23.7 API. Test names identify upstream
//! suite and source line. The runner restarts the process for each test.
#![allow(
    non_camel_case_types,
    non_upper_case_globals,
    non_snake_case,
    dead_code
)]
mod api {
    include!(env!("P162_BINDINGS"));
}
use api::*;
#[cfg(oracle_io)]
use std::ffi::c_void;
use std::ffi::{c_char, CStr, CString};
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::slice;
mod encode;
#[cfg(not(oracle_io))]
mod import;
mod io;
mod items;
mod properties;
mod read;
mod sequence;
mod tile;

unsafe extern "C" {
    fn make_fixture(family: *const c_char, args: *const i32, n: *mut usize) -> *const u8;
    fn copied_matrix() -> i32;
    #[cfg(oracle_io)]
    fn load_io(
        filename: *const c_char,
        bits: i32,
        png: bool,
        image: *mut *mut heif_image,
    ) -> *mut c_void;
    #[cfg(oracle_io)]
    fn free_io(input: *mut c_void);
    fn mock_start(latency: i32, divisor: i32, multiplier: i32);
    fn mock_count() -> i32;
}

// Record only completed assertions. The runner checks the exact source lines
// and parameter values, separately on each provider, before publishing a row.
fn detail(line: usize, value: impl std::fmt::Display) {
    use std::io::Write;
    let mut log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open("branches.tsv")
        .unwrap();
    writeln!(log, "{line}\t{value}").unwrap();
}

#[track_caller]
fn check(err: heif_error) {
    if err.code != 0 {
        panic!("libheif {}.{} {}", err.code, err.subcode, message(err));
    }
}

fn message(e: heif_error) -> String {
    if e.message.is_null() {
        return String::new();
    }
    // SAFETY: used while the originating context is live.
    unsafe { CStr::from_ptr(e.message) }
        .to_string_lossy()
        .into_owned()
}

fn file(name: &str) -> CString {
    let path = PathBuf::from(std::env::var_os("LIBHEIF_TESTS").unwrap())
        .join("data")
        .join(name);
    CString::new(path.as_os_str().as_encoded_bytes()).unwrap()
}
fn fixture(family: &str, values: &[i32]) -> Vec<u8> {
    let mut args = [0i32; 15];
    args[..values.len()].copy_from_slice(values);
    let mut n = 0;
    // SAFETY: names and argument layouts are fixed in the test clients. Copy
    // the thread-local fixture before the next call to the generator.
    unsafe {
        let bytes = make_fixture(
            CString::new(family).unwrap().as_ptr(),
            args.as_ptr(),
            &mut n,
        );
        assert!(!bytes.is_null() && n > 0);
        slice::from_raw_parts(bytes, n).to_vec()
    }
}

macro_rules! owned {
    ($name:ident,$ty:ty,$free:ident) => {
        #[derive(Debug)]
        struct $name(*mut $ty);
        impl Drop for $name {
            fn drop(&mut self) {
                // SAFETY: exactly one owner of each successfully allocated object.
                unsafe { $free(self.0) }
            }
        }
    };
}
owned!(Context, heif_context, heif_context_free);
owned!(Handle, heif_image_handle, heif_image_handle_release);
owned!(Image, heif_image, heif_image_release);
owned!(Encoder, heif_encoder, heif_encoder_release);
owned!(Options, heif_decoding_options, heif_decoding_options_free);
owned!(Track, heif_track, heif_track_release);
owned!(
    Sample,
    heif_raw_sequence_sample,
    heif_raw_sequence_sample_release
);

impl Context {
    fn new() -> Self {
        // SAFETY: ownership transferred to this test.
        let c = unsafe { heif_context_alloc() };
        assert!(!c.is_null());
        Self(c)
    }
    fn read(&self, bytes: &[u8]) -> heif_error {
        // SAFETY: copying reader, bytes remain live for the duration of the call.
        unsafe { heif_context_read_from_memory(self.0, bytes.as_ptr().cast(), bytes.len(), null()) }
    }
    fn from(data: &[u8]) -> Self {
        let c = Self::new();
        check(c.read(data));
        c
    }
    fn open(name: &str) -> Self {
        let c = Self::new();
        // SAFETY: filename lives through the complete read.
        check(unsafe { heif_context_read_from_file(c.0, file(name).as_ptr(), null()) });
        c
    }
    fn try_handle(&self, id: Option<u32>) -> Result<Handle, heif_error> {
        let mut h = null_mut();
        // SAFETY: writable local slot, returned handle has its own lifetime.
        let e = unsafe {
            if let Some(id) = id {
                heif_context_get_image_handle(self.0, id, &mut h)
            } else {
                heif_context_get_primary_image_handle(self.0, &mut h)
            }
        };
        if e.code != 0 {
            assert!(h.is_null());
            return Err(e);
        }
        assert!(!h.is_null());
        Ok(Handle(h))
    }
    fn primary(&self) -> Handle {
        self.try_handle(None).unwrap()
    }
    fn encoder(&self, codec: heif_compression_format) -> Encoder {
        let mut enc = null_mut();
        // SAFETY: encoder is newly acquired.
        check(unsafe { heif_context_get_encoder_for_format(self.0, codec, &mut enc) });
        assert!(!enc.is_null());
        Encoder(enc)
    }
    fn write(&self) -> Self {
        let path = c"roundtrip.heif";
        let r = Self::new();
        // SAFETY: each test writes to an isolated directory. The second context
        // opens the file after the first has returned from the writer.
        unsafe {
            check(heif_context_write_to_file(self.0, path.as_ptr()));
            check(heif_context_read_from_file(r.0, path.as_ptr(), null()));
        }
        r
    }
}
const NATIVE: (heif_colorspace, heif_chroma) = (heif_colorspace_undefined, heif_chroma_undefined);
const PLANAR: (heif_colorspace, heif_chroma) = (heif_colorspace_RGB, heif_chroma_444);
const RGB: (heif_colorspace, heif_chroma) = (heif_colorspace_RGB, heif_chroma_interleaved_RGB);
const YUV: (heif_colorspace, heif_chroma) = (heif_colorspace_YCbCr, heif_chroma_420);
const CHANNELS: [heif_channel; 3] = [heif_channel_R, heif_channel_G, heif_channel_B];

impl Options {
    fn new() -> Self {
        // SAFETY: freshly allocated.
        let p = unsafe { heif_decoding_options_alloc() };
        assert!(!p.is_null());
        Self(p)
    }
}
impl Handle {
    fn size(&self) -> (i32, i32) {
        // SAFETY: borrowed live handle.
        unsafe {
            (
                heif_image_handle_get_width(self.0),
                heif_image_handle_get_height(self.0),
            )
        }
    }
    fn decode(
        &self,
        layout: (heif_colorspace, heif_chroma),
        tile: Option<(u32, u32)>,
        options: Option<&Options>,
    ) -> Result<Image, heif_error> {
        let mut image = null_mut();
        let p = options.map_or(null(), |o| o.0.cast_const());
        // SAFETY: input handle, options and output slot remain live.
        let e = unsafe {
            if let Some((x, y)) = tile {
                heif_image_handle_decode_image_tile(self.0, &mut image, layout.0, layout.1, p, x, y)
            } else {
                heif_decode_image(self.0, &mut image, layout.0, layout.1, p)
            }
        };
        if e.code != 0 {
            assert!(image.is_null());
            return Err(e);
        }
        assert!(!image.is_null());
        Ok(Image(image))
    }
    fn tiling(&self, transformed: bool) -> heif_image_tiling {
        let mut t = heif_image_tiling::default();
        // SAFETY: t has the public header's layout.
        check(unsafe { heif_image_handle_get_image_tiling(self.0, transformed as i32, &mut t) });
        t
    }
}
impl Image {
    fn size(&self) -> (i32, i32) {
        // SAFETY: borrowed live image.
        unsafe {
            (
                heif_image_get_primary_width(self.0),
                heif_image_get_primary_height(self.0),
            )
        }
    }
    fn plane(&self, c: heif_channel, width: usize, height: usize, bytes: usize) -> Vec<u8> {
        let mut stride = 0;
        // SAFETY: read exactly the asserted dimensions, using the stride supplied
        // by the library. Each row is copied before releasing the image.
        unsafe {
            assert_eq!(heif_image_get_width(self.0, c), width as i32);
            assert_eq!(heif_image_get_height(self.0, c), height as i32);
            let p = heif_image_get_plane_readonly2(self.0, c, &mut stride);
            assert!(!p.is_null() && stride >= width * bytes);
            let mut out = Vec::with_capacity(width * height * bytes);
            for y in 0..height {
                out.extend_from_slice(slice::from_raw_parts(p.add(y * stride), width * bytes));
            }
            out
        }
    }
}

fn plugins() {
    let path = CString::new(std::env::var("P162_MODULES").unwrap()).unwrap();
    let mut n = 0;
    // SAFETY: suite requires an isolated, trusted plugin directory.
    unsafe {
        check(heif_init(null_mut()));
        check(heif_load_plugins(path.as_ptr(), null_mut(), &mut n, 0));
    }
    assert!(n > 0);
}

const MONO: (heif_colorspace, heif_chroma) = (heif_colorspace_monochrome, heif_chroma_planar);

impl Image {
    fn new(w: i32, h: i32, layout: (heif_colorspace, heif_chroma)) -> Self {
        let mut image = null_mut();
        // SAFETY: fresh output image, ownership transferred.
        check(unsafe { heif_image_create(w, h, layout.0, layout.1, &mut image) });
        assert!(!image.is_null());
        Self(image)
    }
    fn add(&mut self, c: heif_channel, w: i32, h: i32, bits: i32, fill: impl Fn(i32, i32) -> u16) {
        let mut stride = 0;
        // SAFETY: writes only active pixels in the just-created plane. This
        // helper is restricted to one component per sample.
        unsafe {
            check(heif_image_add_plane(self.0, c, w, h, bits));
            let ptr = heif_image_get_plane2(self.0, c, &mut stride);
            let bytes = if bits > 8 { 2 } else { 1 };
            assert!(!ptr.is_null() && stride >= w as usize * bytes);
            for y in 0..h {
                let row =
                    slice::from_raw_parts_mut(ptr.add(y as usize * stride), w as usize * bytes);
                for (x, b) in row.chunks_exact_mut(bytes).enumerate() {
                    let v = fill(x as i32, y);
                    if bytes == 1 {
                        b[0] = v as u8
                    } else {
                        b.copy_from_slice(&v.to_ne_bytes())
                    }
                }
            }
        }
    }
    fn mono(w: i32, h: i32) -> Self {
        let mut i = Self::new(w, h, MONO);
        i.add(heif_channel_Y, w, h, 8, |x, y| ((y * w + x) & 255) as u16);
        i
    }
}
impl Context {
    fn encode(&self, img: &Image, enc: &Encoder) -> Handle {
        let mut p = null_mut();
        // SAFETY: live inputs for synchronous call, test assumes ownership of the handle.
        check(unsafe { heif_context_encode_image(self.0, img.0, enc.0, null(), &mut p) });
        assert!(!p.is_null());
        Handle(p)
    }
    fn mask(&self) -> Handle {
        self.encode(&Image::mono(8, 8), &self.encoder(heif_compression_mask))
    }
}
impl Handle {
    fn id(&self) -> u32 {
        // SAFETY: live borrowed handle.
        unsafe { heif_image_handle_get_item_id(self.0) }
    }
}
#[cfg(oracle_io)]
owned!(Input, c_void, free_io);
impl Image {
    fn rgb() -> Self {
        let mut i = Self::new(1024, 768, PLANAR);
        let colors = [
            [1, 255, 2],
            [4, 5, 255],
            [255, 6, 7],
            [8, 9, 255],
            [253, 10, 11],
            [13, 252, 12],
        ];
        for (k, c) in CHANNELS.into_iter().enumerate() {
            i.add(c, 1024, 768, 8, |x, y| {
                let column = if x < 341 {
                    0
                } else if x < 682 {
                    1
                } else {
                    2
                };
                colors[if y < 384 { column } else { column + 3 }][k]
            });
        }
        i
    }
    fn yuv(w: i32, h: i32, bits: i32) -> Self {
        let mut i = Self::new(w, h, YUV);
        for (c, s) in [
            (heif_channel_Y, 1),
            (heif_channel_Cb, 2),
            (heif_channel_Cr, 2),
        ] {
            i.add(c, (w + s - 1) / s, (h + s - 1) / s, bits, |_, _| {
                1 << (bits - 1)
            });
        }
        i
    }
}
owned!(RegionItem, heif_region_item, heif_region_item_release);
owned!(Region, heif_region, heif_region_release);

fn string(s: *const c_char) -> String {
    assert!(!s.is_null());
    // SAFETY: test callers supply live NUL-terminated library strings.
    unsafe { CStr::from_ptr(s) }.to_str().unwrap().to_owned()
}
owned!(Encoding, heif_encoding_options, heif_encoding_options_free);
owned!(Text, heif_text_item, heif_text_item_release);
owned!(Clock, heif_tai_clock_info, heif_tai_clock_info_release);
owned!(
    Timestamp,
    heif_tai_timestamp_packet,
    heif_tai_timestamp_packet_release
);
