// SPDX-License-Identifier: LGPL-3.0-or-later
//! Built-in still encoders. Descriptors and parameter lists are immutable;
//! only the encoder object owns the current values.
mod parameters;
mod settings;

use crate::{Error, Failure, NULL, context::Context, error, guarded};
use parameters::{Table, aom_threads};
use std::{
    ffi::{CStr, CString, c_char, c_void},
    ptr,
    sync::LazyLock,
};

const HEVC: i32 = 1;
const AV1: i32 = 4;
const UNKNOWN: Error = error(5, 2005, c"Unsupported encoder parameter");
const INVALID: Error = error(5, 2006, c"Invalid parameter value");

unsafe extern "C" {
    fn aom_codec_av1_cx() -> *const c_void;
    fn aom_codec_iface_name(iface: *const c_void) -> *const c_char;
    fn aom_codec_version() -> i32;
    fn heif_rs_aom_has_iq() -> i32;
}

static X265_NAME: LazyLock<CString> = LazyLock::new(|| {
    let version = heif_heic::EncoderBackend::X265.version().unwrap_or("null");
    let name = format!("x265 HEVC encoder ({version})");
    if name.len() + 1 < 80 {
        if let Ok(name) = CString::new(name) {
            return name;
        }
    }
    c"x265 HEVC encoder".to_owned()
});

struct Descriptor {
    id: &'static CStr,
    format: i32,
}

static BUILTINS: [Descriptor; 2] = [
    Descriptor {
        id: c"x265",
        format: HEVC,
    },
    Descriptor {
        id: c"aom",
        format: AV1,
    },
];

impl Descriptor {
    fn label(&self) -> *const c_char {
        if self.format == HEVC {
            return X265_NAME.as_ptr();
        }
        // SAFETY: libaom owns the AV1 encoder interface and its static name.
        unsafe {
            let iface = aom_codec_av1_cx();
            if !iface.is_null() {
                let name = aom_codec_iface_name(iface);
                if !name.is_null() && CStr::from_ptr(name).count_bytes() < 80 {
                    return name;
                }
            }
        }
        c"AOMedia AV1 encoder".as_ptr()
    }

    fn matches(&self, format: i32, name: Option<&CStr>) -> bool {
        (format == 0 || format == self.format) && name.is_none_or(|s| self.id == s)
    }
}

// Values are snapshots, independent of the heif_context and other encoders.
#[derive(Clone)]
pub(crate) struct Encoder {
    pub(crate) format: i32,
    pub(crate) quality: u8,
    pub(crate) lossless: bool,
    pub(crate) chroma: &'static str,
    pub(crate) tune: &'static str,
    pub(crate) preset: &'static str,
    pub(crate) tu_intra_depth: u32,
    pub(crate) complexity: u32,
    pub(crate) complexity_set: bool,
    // Public and private x265 options may target the same native control.
    // The plugin retains the last occurrence of each key in insertion order.
    pub(crate) quality_after_crf: bool,
    pub(crate) complexity_after_rd: bool,
    pub(crate) threads: u32,
    pub(crate) speed: u32,
    pub(crate) realtime: bool,
    pub(crate) auto_tiles: bool,
    pub(crate) enable_intrabc: bool,
    pub(crate) min_q: u32,
    pub(crate) max_q: u32,
    pub(crate) alpha_quality: Option<u8>,
    pub(crate) alpha_min_q: Option<u32>,
    pub(crate) alpha_max_q: Option<u32>,
    pub(crate) lossless_alpha: bool,
    pub(crate) logging: i32,
    pub(crate) custom: Vec<(String, String)>,
}

impl Encoder {
    fn new(format: i32) -> Self {
        Self {
            format,
            quality: 50,
            lossless: false,
            chroma: "420",
            tune: if format == AV1 { "auto" } else { "ssim" },
            preset: "slow",
            tu_intra_depth: 2,
            // x265's descriptor stores 50 but has_default is zero. An unset
            // complexity reads back as zero and must not alter the preset.
            complexity: 0,
            complexity_set: false,
            quality_after_crf: false,
            complexity_after_rd: false,
            threads: if format == AV1 {
                aom_threads() as u32
            } else {
                1
            },
            speed: 6,
            realtime: false,
            auto_tiles: false,
            enable_intrabc: true,
            min_q: 0,
            max_q: 63,
            alpha_quality: None,
            alpha_min_q: None,
            alpha_max_q: None,
            lossless_alpha: false,
            logging: if format == HEVC { -1 } else { 0 },
            custom: Vec::new(),
        }
    }

    fn table(&self) -> &'static Table {
        if self.format == AV1 {
            &parameters::AOM
        } else {
            &parameters::X265
        }
    }
}

#[unsafe(no_mangle)]
extern "C" fn heif_have_encoder_for_format(format: i32) -> i32 {
    i32::from(BUILTINS.iter().any(|d| d.matches(format, None)))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_get_encoder_descriptors(
    format: i32,
    name: *const c_char,
    out: *mut *const Descriptor,
    capacity: i32,
) -> i32 {
    let name = if name.is_null() {
        None
    } else {
        // SAFETY: the caller supplied a terminated encoder ID.
        Some(unsafe { CStr::from_ptr(name) })
    };
    let selected = BUILTINS.iter().filter(|d| d.matches(format, name));
    if out.is_null() {
        return selected.count() as i32;
    }
    let mut count = 0;
    for d in selected.take(capacity.max(0) as usize) {
        // SAFETY: the caller grants capacity writable descriptor slots.
        unsafe { out.add(count).write(d) };
        count += 1;
    }
    count as i32
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_get_encoder_descriptors(
    _ctx: *mut Context,
    format: i32,
    name: *const c_char,
    out: *mut *const Descriptor,
    capacity: i32,
) -> i32 {
    // SAFETY: identical caller contract to the replacement API.
    unsafe { heif_get_encoder_descriptors(format, name, out, capacity) }
}

#[unsafe(no_mangle)]
extern "C" fn heif_encoder_descriptor_get_name(d: Option<&Descriptor>) -> *const c_char {
    d.map_or(ptr::null(), Descriptor::label)
}

#[unsafe(no_mangle)]
extern "C" fn heif_encoder_descriptor_get_id_name(d: Option<&Descriptor>) -> *const c_char {
    d.map_or(ptr::null(), |d| d.id.as_ptr())
}

#[unsafe(no_mangle)]
extern "C" fn heif_encoder_descriptor_get_compression_format(d: Option<&Descriptor>) -> i32 {
    d.map_or(0, |d| d.format)
}

// The two built-ins support both modes. Keep the historical misspellings.
macro_rules! capability {
    ($name:ident) => {
        #[unsafe(no_mangle)]
        extern "C" fn $name(d: Option<&Descriptor>) -> i32 {
            i32::from(d.is_some())
        }
    };
}
capability!(heif_encoder_descriptor_supports_lossy_compression);
capability!(heif_encoder_descriptor_supports_lossless_compression);
capability!(heif_encoder_descriptor_supportes_lossy_compression);
capability!(heif_encoder_descriptor_supportes_lossless_compression);

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_get_encoder(
    _ctx: *mut Context,
    descriptor: Option<&Descriptor>,
    out: *mut *mut Encoder,
) -> Error {
    guarded(|| {
        let descriptor = descriptor.ok_or(NULL)?;
        if out.is_null() {
            return Err(NULL);
        }
        let encoder = Box::new(Encoder::new(descriptor.format));
        // SAFETY: out is a writable result slot; ownership goes to the caller.
        unsafe { out.write(Box::into_raw(encoder)) };
        Ok(())
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_get_encoder_for_format(
    ctx: *mut Context,
    format: i32,
    out: *mut *mut Encoder,
) -> Error {
    if out.is_null() {
        return NULL;
    }
    let Some(d) = BUILTINS.iter().find(|d| d.matches(format, None)) else {
        // SAFETY: out is a writable result slot.
        unsafe { out.write(ptr::null_mut()) };
        return Failure::Unsupported.into();
    };
    // SAFETY: descriptor is static, out has the same contract as above.
    unsafe { heif_context_get_encoder(ctx, Some(d), out) }
}

#[unsafe(no_mangle)]
extern "C" fn heif_encoder_get_name(encoder: Option<&Encoder>) -> *const c_char {
    encoder.map_or(ptr::null(), |e| {
        BUILTINS[usize::from(e.format == AV1)].label()
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_encoder_release(encoder: *mut Encoder) {
    if !encoder.is_null() {
        // SAFETY: the caller transfers back a single owned encoder.
        drop(unsafe { Box::from_raw(encoder) });
    }
}

// SAFETY: caller must keep non-null input readable and terminated for 'a.
unsafe fn text<'a>(value: *const c_char) -> Result<&'a str, Error> {
    if value.is_null() {
        return Err(NULL);
    }
    // SAFETY: required by this helper's contract.
    unsafe { CStr::from_ptr(value) }
        .to_str()
        .map_err(|_| INVALID)
}
