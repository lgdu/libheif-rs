// SPDX-License-Identifier: LGPL-3.0-or-later
//! Layout from heif_color.h and heif_decoding.h, libheif 1.23.7.
use super::{Error, UNSUPPORTED};
use std::ffi::{c_char, c_int, c_void};
use std::ptr::{self, addr_of, addr_of_mut};

#[repr(C)]
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Color {
    pub(super) version: u8,
    pub(super) down: c_int,
    pub(super) up: c_int,
    pub(super) only_preferred: u8,
}

const COLOR: Color = Color {
    version: 1,
    down: 2,
    up: 2,
    only_preferred: 0,
};

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_color_conversion_options_set_defaults(out: *mut Color) {
    if !out.is_null() {
        // SAFETY: a non-null output points to a writable standalone v1 struct.
        unsafe {
            out.write(Color {
                only_preferred: 1,
                ..COLOR
            })
        };
    }
}

type Progress = Option<unsafe extern "C" fn(c_int, c_int, *mut c_void)>;

#[repr(C)]
pub(super) struct Options {
    pub(super) version: u8,
    pub(super) ignore_transformations: u8,
    pub(super) start_progress: Progress,
    pub(super) on_progress: Progress,
    pub(super) end_progress: Option<unsafe extern "C" fn(c_int, *mut c_void)>,
    pub(super) progress_user_data: *mut c_void,
    pub(super) convert_hdr_to_8bit: u8,
    pub(super) strict_decoding: u8,
    pub(super) decoder_id: *const c_char,
    pub(super) color_conversion_options: Color,
    pub(super) cancel_decoding: Option<unsafe extern "C" fn(*mut c_void) -> c_int>,
    pub(super) color_conversion_options_ext: *mut c_void,
    pub(super) ignore_sequence_editlist: c_int,
    pub(super) output_image_nclx_profile: *mut c_void,
    pub(super) num_library_threads: c_int,
    pub(super) num_codec_threads: c_int,
    pub(super) autocorrect_broken_input: u8,
    pub(super) output_image_nclx_profile_passthrough: u8,
}

impl Default for Options {
    fn default() -> Self {
        // SAFETY: integer zero and null are valid for all fields including
        // nullable function pointers. The embedded color defaults differ.
        let empty = unsafe { std::mem::zeroed::<Self>() };
        Self {
            version: 10,
            color_conversion_options: COLOR,
            ..empty
        }
    }
}

#[unsafe(no_mangle)]
extern "C" fn heif_decoding_options_alloc() -> *mut Options {
    Box::into_raw(Box::default())
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_decoding_options_free(p: *mut Options) {
    if !p.is_null() {
        // SAFETY: heif_decoding_options_alloc transfers exactly one box.
        drop(unsafe { Box::from_raw(p) });
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_decoding_options_copy(dst: *mut Options, src: *const Options) {
    if src.is_null() || dst.is_null() || ptr::eq(dst, src) {
        return;
    }
    // Do not form &Options over a caller's older, possibly shorter object.
    // SAFETY: both pointers have a version byte and storage up through the
    // indicated version. Copy fields, not padding or the destination version.
    let version = unsafe { (*src).version.min((*dst).version) };
    if !(1..=10).contains(&version) {
        return;
    }
    macro_rules! fields {
        ($v:literal, $($key:ident),+) => {
            if version >= $v {
                // SAFETY: the version guard covers each named field on both
                // sides. Use raw copies so even padding need not be initialized.
                unsafe { $(ptr::copy(addr_of!((*src).$key),addr_of_mut!((*dst).$key),1);)+ }
            }
        };
    }
    fields!(
        1,
        ignore_transformations,
        start_progress,
        on_progress,
        end_progress,
        progress_user_data
    );
    fields!(2, convert_hdr_to_8bit);
    fields!(3, strict_decoding);
    fields!(4, decoder_id);
    fields!(5, color_conversion_options);
    fields!(6, cancel_decoding);
    fields!(7, color_conversion_options_ext);
    fields!(
        8,
        ignore_sequence_editlist,
        output_image_nclx_profile,
        num_library_threads,
        num_codec_threads
    );
    fields!(9, autocorrect_broken_input);
    fields!(10, output_image_nclx_profile_passthrough);
}

// Fail explicitly for requests the primary RGB path cannot implement.
pub(super) unsafe fn codec_threads(src: *const Options) -> Result<i32, Error> {
    let mut o = Options::default();
    // SAFETY: src is null or a caller-provided versioned options struct.
    unsafe { heif_decoding_options_copy(&mut o, src) };
    if o.ignore_transformations != 0
        || o.strict_decoding != 0
        || o.start_progress.is_some()
        || o.on_progress.is_some()
        || o.end_progress.is_some()
        || o.cancel_decoding.is_some()
        || !o.decoder_id.is_null()
        || o.color_conversion_options != COLOR
        || !o.color_conversion_options_ext.is_null()
        || !o.output_image_nclx_profile.is_null()
        || o.autocorrect_broken_input != 0
        || o.output_image_nclx_profile_passthrough != 0
    {
        return Err(UNSUPPORTED);
    }
    Ok(o.num_codec_threads)
}
