// SPDX-License-Identifier: LGPL-3.0-or-later
//! libheif 1.23.7 distinguishes prefix sniffing from parsing a complete ftyp.
use crate::{ALLOCATION, Error, Failure, NULL, error, guarded, heif_error_success};
use heif_core::Brand;
use std::ffi::{c_char, c_void};

unsafe extern "C" {
    fn malloc(size: usize) -> *mut c_void;
    fn free(ptr: *mut c_void);
}

const INVALID: Error = error(2, 101, c"Invalid file type box size");
const LIMIT: usize = 1000;

// SAFETY: non-null input is readable for the declared length. Do not use
// CStr here: the four character code is not necessarily NUL-terminated.
unsafe fn code(s: *const c_char) -> u32 {
    if s.is_null() {
        return 0;
    }
    let mut result = 0;
    for i in 0..4 {
        // SAFETY: the API takes four bytes or a shorter terminated string.
        let b = unsafe { *s.add(i) } as u8;
        if b == 0 {
            return 0;
        }
        result = result << 8 | u32::from(b);
    }
    result
}
unsafe fn input<'a>(data: *const u8, len: i32) -> &'a [u8] {
    if data.is_null() || len <= 0 {
        return &[];
    }
    // SAFETY: caller guarantees a readable prefix of len bytes for the call.
    unsafe { std::slice::from_raw_parts(data, len as usize) }
}
fn at(data: &[u8], offset: usize) -> Brand {
    match data.get(offset..offset + 4) {
        Some(b) if !b.contains(&0) => b.try_into().unwrap(),
        _ => [0; 4],
    }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_fourcc_to_brand(s: *const c_char) -> u32 {
    // SAFETY: see code.
    unsafe { code(s) }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_brand_to_fourcc(brand: u32, out: *mut c_char) {
    if !out.is_null() {
        // SAFETY: exactly four writable bytes, no trailing NUL.
        unsafe { out.cast::<[u8; 4]>().write(brand.to_be_bytes()) };
    }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_read_main_brand(data: *const u8, len: i32) -> u32 {
    // SAFETY: the caller supplies a readable prefix.
    u32::from_be_bytes(at(unsafe { input(data, len) }, 8))
}
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_read_minor_version_brand(data: *const u8, len: i32) -> u32 {
    // SAFETY: the caller supplies a readable prefix.
    u32::from_be_bytes(at(unsafe { input(data, len) }, 12))
}
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_main_brand(data: *const u8, len: i32) -> i32 {
    // SAFETY: the caller supplies a readable prefix.
    match &at(unsafe { input(data, len) }, 8) {
        b"heic" => 1,
        b"heix" => 2,
        b"hevc" => 3,
        b"hevx" => 4,
        b"heim" => 5,
        b"heis" => 6,
        b"hevm" => 7,
        b"hevs" => 8,
        b"mif1" => 9,
        b"msf1" => 10,
        b"avif" => 11,
        b"avis" => 12,
        b"vvic" => 13,
        b"j2ki" => 17,
        b"j2is" => 18,
        _ => 0,
    }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_check_filetype(data: *const u8, len: i32) -> i32 {
    // SAFETY: the caller supplies a readable prefix.
    let b = unsafe { input(data, len) };
    if b.len() < 8 {
        return 3;
    }
    if &b[4..8] != b"ftyp" {
        return 0;
    }
    if b.len() < 12 {
        return 3;
    }
    match &at(b, 8) {
        b"heic" | b"heix" | b"avif" | b"jpeg" | b"j2ki" => 1,
        b"mif1" | b"mif2" => 3,
        _ => 2,
    }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_check_jpeg_filetype(data: *const u8, len: i32) -> i32 {
    // SAFETY: the caller supplies a readable prefix.
    let b = unsafe { input(data, len) };
    if b.len() < 4 {
        return -1;
    }
    i32::from(b.starts_with(&[255, 216, 255]) && b[3] & 0xf0 == 0xe0)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_get_file_mime_type(data: *const u8, len: i32) -> *const c_char {
    // SAFETY: the caller supplies a readable prefix.
    let b = unsafe { input(data, len) };
    match &at(b, 8) {
        b"heic" | b"heix" | b"heim" | b"heis" => c"image/heic",
        b"hevc" | b"hevx" | b"hevm" | b"hevs" => c"image/heic-sequence",
        b"mif1" => c"image/heif",
        b"msf1" => c"image/heif-sequence",
        b"avif" => c"image/avif",
        b"avis" => c"image/avif-sequence",
        b"avci" => c"image/avci",
        b"avcs" => c"image/avcs",
        b"j2ki" => c"image/hej2k",
        b"j2is" => c"image/j2is",
        b"mif3" => match &at(b, 12) {
            b"avif" => c"image/avif",
            b"heic" | b"heix" | b"heim" | b"heis" => c"image/heic",
            _ => c"image/heif",
        },
        _ if b.starts_with(b"\xff\xd8\xff\xe0\0\x10JFIF\0\x01")
            || (b.starts_with(b"\xff\xd8\xff\xe1") && b.get(6..12) == Some(b"Exif\0\0")) =>
        {
            c"image/jpeg"
        }
        _ if b.starts_with(b"\x89PNG\r\n\x1a\n") => c"image/png",
        _ => c"",
    }
    .as_ptr()
}

// This query accepts an incomplete last FourCC like Box_ftyp::parse, but
// the structural decoder continues to require a whole number of brands.
fn brands(data: &[u8], probe: bool) -> Result<&[[u8; 4]], Error> {
    if data.is_empty() {
        return Err(error(5, 2006, c"Empty file type prefix"));
    }
    let size = data.first_chunk::<4>().ok_or(Failure::Truncated)?;
    let (size, header) = match u32::from_be_bytes(*size) {
        1 => (
            u64::from_be_bytes(
                *data
                    .get(8..)
                    .and_then(<[u8]>::first_chunk)
                    .ok_or(Failure::Truncated)?,
            ),
            16,
        ),
        n => (u64::from(n), 8),
    };
    if data.get(4..8).ok_or(Failure::Truncated)? != b"ftyp" {
        if probe && size > data.len() as u64 {
            return Err(Failure::Truncated.into());
        }
        return Err(Failure::Invalid.into());
    }
    if size > data.len() as u64 {
        return Err(Failure::Truncated.into());
    }
    let body = data.get(header + 8..size as usize).ok_or(INVALID)?;
    if body.len() / 4 > LIMIT {
        return Err(Failure::Limit.into());
    }
    // SAFETY: arrays of four u8 have byte alignment. Ignore 1–3 trailing bytes.
    Ok(unsafe { std::slice::from_raw_parts(body.as_ptr().cast(), body.len() / 4) })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_has_compatible_brand(
    data: *const u8,
    len: i32,
    key: *const c_char,
) -> i32 {
    // SAFETY: caller supplies a FourCC and the indicated prefix.
    let (key, b) = unsafe { (code(key), input(data, len)) };
    if key == 0 || b.is_empty() {
        return -1;
    }
    match brands(b, true) {
        Ok(v) => i32::from(v.contains(&key.to_be_bytes())),
        Err(e) if e.subcode == 100 => -1,
        Err(_) => -2,
    }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_list_compatible_brands(
    data: *const u8,
    len: i32,
    out: *mut *mut u32,
    count: *mut i32,
) -> Error {
    guarded(|| {
        if data.is_null() || out.is_null() || count.is_null() {
            return Err(NULL);
        }
        // SAFETY: caller supplies an input prefix and two separate writable slots.
        let values = brands(unsafe { input(data, len) }, false)?;
        // SAFETY: space for all values, also return a freeable empty list.
        unsafe {
            let ptr = malloc(std::mem::size_of_val(values).max(1)).cast::<u32>();
            if ptr.is_null() {
                return Err(ALLOCATION);
            }
            for (i, &v) in values.iter().enumerate() {
                ptr.add(i).write(u32::from_be_bytes(v));
            }
            out.write(ptr);
            count.write(values.len() as i32);
        }
        Ok(())
    })
}
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_free_list_of_compatible_brands(list: *mut u32) {
    // SAFETY: null or an allocation returned by heif_list_compatible_brands, once.
    unsafe { free(list.cast()) }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_has_compatible_filetype(data: *const u8, len: i32) -> Error {
    if data.is_null() {
        return NULL;
    }
    // SAFETY: the caller supplies a readable prefix.
    let b = unsafe { input(data, len) };
    let values = match brands(b, false) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let known = |v: &Brand| {
        matches!(
            v,
            b"avif"
                | b"heic"
                | b"heix"
                | b"j2ki"
                | b"jpeg"
                | b"miaf"
                | b"mif1"
                | b"mif2"
                | b"mif3"
                | b"msf1"
                | b"isom"
                | b"mp41"
                | b"mp42"
        )
    };
    if known(&at(b, 8)) || values.iter().any(known) {
        heif_error_success
    } else {
        error(2, 3001, c"No supported brands found")
    }
}
