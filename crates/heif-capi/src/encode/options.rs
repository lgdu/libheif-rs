// SPDX-License-Identifier: LGPL-3.0-or-later
use crate::options::{COLOR, Color, Profile};
use heif_core::GridTransform;
use std::{
    ffi::c_void,
    ptr::{self, addr_of, addr_of_mut},
};

#[repr(C)]
pub(crate) struct EncodingOptions {
    pub(crate) version: u8,
    pub(crate) save_alpha: u8,
    pub(crate) mac_compat: u8,
    pub(crate) save_both: u8,
    pub(crate) output_nclx_profile: *mut Profile,
    pub(crate) no_nclx: u8,
    pub(crate) image_orientation: i32,
    pub(crate) color_conversion_options: Color,
    pub(crate) prefer_short: u8,
    pub(crate) unci_parameters: *const c_void,
}

impl Default for EncodingOptions {
    fn default() -> Self {
        Self {
            version: 8,
            save_alpha: 1,
            mac_compat: 0,
            save_both: 0,
            output_nclx_profile: ptr::null_mut(),
            no_nclx: 0,
            image_orientation: 1,
            color_conversion_options: COLOR,
            prefer_short: 1,
            unci_parameters: ptr::null(),
        }
    }
}

#[unsafe(no_mangle)]
extern "C" fn heif_encoding_options_alloc() -> *mut EncodingOptions {
    Box::into_raw(Box::default())
}
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_encoding_options_free(options: *mut EncodingOptions) {
    if !options.is_null() {
        // SAFETY: one allocation returned by heif_encoding_options_alloc.
        drop(unsafe { Box::from_raw(options) });
    }
}

#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn heif_encoding_options_copy(
    dst: *mut EncodingOptions,
    src: *const EncodingOptions,
) {
    if src.is_null() || dst.is_null() || ptr::eq(dst, src) {
        return;
    }
    // SAFETY: both versions start with a byte. A shorter prefix need not
    // have room for the rest of the current struct or its tail padding.
    let version = unsafe { (*dst).version.min((*src).version) };
    if !(1..=8).contains(&version) {
        return;
    }
    macro_rules! fields {
        ($v:literal, $($key:ident),+) => {
            if version >= $v {
                // SAFETY: only fields present at both ends are addressed.
                unsafe {$(ptr::copy(addr_of!((*src).$key),addr_of_mut!((*dst).$key),1);)+}
            }
        };
    }
    fields!(1, save_alpha);
    fields!(2, mac_compat);
    fields!(3, save_both);
    fields!(4, output_nclx_profile, no_nclx);
    fields!(5, image_orientation);
    fields!(6, color_conversion_options);
    fields!(7, prefer_short);
    fields!(8, unci_parameters);
}

#[unsafe(no_mangle)]
extern "C" fn heif_orientation_concat(first: i32, second: i32) -> i32 {
    i32::from(GridTransform::concat_orientation(
        first.try_into().unwrap_or(0),
        second.try_into().unwrap_or(0),
    ))
}
