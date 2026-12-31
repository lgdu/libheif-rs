// SPDX-License-Identifier: LGPL-3.0-or-later
//! Built-in still encoders. Descriptors and parameter lists are immutable;
//! only the encoder object owns the current values.
pub(crate) mod parameters;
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
    fn heif_rs_x265_available() -> i32;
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

pub(crate) struct Descriptor {
    pub(crate) id: std::borrow::Cow<'static, CStr>,
    pub(crate) format: i32,
    pub(crate) external: Option<CString>,
    pub(crate) priority: i32,
    pub(crate) lossy: bool,
    pub(crate) lossless: bool,
}

static BUILTINS: [Descriptor; 4] = [
    Descriptor {
        id: std::borrow::Cow::Borrowed(c"x265"),
        external: None,
        priority: 100,
        lossy: true,
        lossless: true,
        format: HEVC,
    },
    Descriptor {
        id: std::borrow::Cow::Borrowed(c"aom"),
        external: None,
        priority: 60,
        lossy: true,
        lossless: true,
        format: AV1,
    },
    Descriptor {
        id: std::borrow::Cow::Borrowed(c"uncompressed"),
        format: 8,
        external: None,
        priority: 60,
        lossy: false,
        lossless: true,
    },
    Descriptor {
        id: std::borrow::Cow::Borrowed(c"mask"),
        format: 9,
        external: None,
        priority: 60,
        lossy: true,
        lossless: true,
    },
];

impl Descriptor {
    fn label(&self) -> *const c_char {
        if let Some(v) = &self.external {
            return v.as_ptr();
        }
        if self.format == 9 {
            return c"mask".as_ptr();
        }
        if self.format == 8 {
            return c"builtin".as_ptr();
        }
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
        (format == 0 || format == self.format) && name.is_none_or(|s| self.id.as_ref() == s)
    }
}

// Values are snapshots, independent of the heif_context and other encoders.
#[derive(Clone)]
pub(crate) struct Encoder {
    pub(crate) session: Option<std::sync::Arc<crate::plugins::Session>>,
    pub(crate) format: i32,
    pub(crate) preserve_capture: bool,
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
    // libheif creates the auxiliary encoder with a copy of the public
    // controls. An absent alpha quality inherits the color quality.
    pub(crate) fn encode_mode(&self, alpha: bool) -> heif_pixels::EncodeMode {
        use heif_pixels::EncodeMode;
        if self.lossless || (alpha && self.lossless_alpha) {
            EncodeMode::Lossless
        } else if alpha {
            EncodeMode::Lossy(self.alpha_quality.unwrap_or(self.quality))
        } else {
            EncodeMode::Lossy(self.quality)
        }
    }

    pub(crate) fn quantizers(&self, alpha: bool) -> (u32, u32) {
        if alpha && self.lossless_alpha {
            (0, 0)
        } else if alpha {
            (
                self.alpha_min_q.unwrap_or(self.min_q),
                self.alpha_max_q.unwrap_or(self.max_q),
            )
        } else {
            (self.min_q, self.max_q)
        }
    }

    pub(crate) fn new(format: i32) -> Self {
        Self {
            session: None,
            format,
            preserve_capture: false,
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
        if matches!(self.format, 8 | 9) || self.session.is_some() {
            &parameters::UNCI
        } else if self.format == AV1 {
            &parameters::AOM
        } else {
            &parameters::X265
        }
    }
}

#[unsafe(no_mangle)]
extern "C" fn heif_have_encoder_for_format(format: i32) -> i32 {
    i32::from(!providers(&crate::plugins::encoders(), format, None).is_empty())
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
    let modules = crate::plugins::encoders();
    let selected = providers(&modules, format, name).into_iter();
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
    ($name:ident,$lossy:expr) => {
        #[unsafe(no_mangle)]
        extern "C" fn $name(d: Option<&Descriptor>) -> i32 {
            i32::from(d.is_some_and(|v| if $lossy { v.lossy } else { v.lossless }))
        }
    };
}
capability!(heif_encoder_descriptor_supports_lossy_compression, true);
capability!(heif_encoder_descriptor_supports_lossless_compression, false);
capability!(heif_encoder_descriptor_supportes_lossy_compression, true);
capability!(
    heif_encoder_descriptor_supportes_lossless_compression,
    false
);

// Selection and allocation must use the same registry snapshot. A concurrent
// unload may retire a module but cannot invalidate a selection in progress.
fn open_encoder(
    descriptor: &Descriptor,
    modules: &[std::sync::Arc<crate::plugins::Registration>],
    out: &mut std::mem::MaybeUninit<*mut Encoder>,
) -> Error {
    guarded(|| {
        let mut encoder = Box::new(Encoder::new(descriptor.format));
        if descriptor.external.is_some() {
            encoder.session = Some(crate::plugins::Session::new(descriptor, modules)?)
        }
        out.write(Box::into_raw(encoder));
        Ok(())
    })
}

#[unsafe(no_mangle)]
extern "C" fn heif_context_get_encoder(
    _ctx: *mut Context,
    descriptor: *const Descriptor,
    out: Option<&mut std::mem::MaybeUninit<*mut Encoder>>,
) -> Error {
    let Some(out) = out else { return NULL };
    if descriptor.is_null() {
        return NULL;
    }
    // Compare opaque identities before borrowing the registered descriptor.
    let modules = crate::plugins::encoders();
    let Some(d) = BUILTINS
        .iter()
        .chain(modules.iter().filter_map(|m| m.encoder.as_ref()))
        .find(|d| ptr::eq(*d, descriptor))
    else {
        return error(11, 6000, c"Cannot load plugin");
    };
    open_encoder(d, &modules, out)
}

#[unsafe(no_mangle)]
extern "C" fn heif_context_get_encoder_for_format(
    _ctx: *mut Context,
    format: i32,
    out: Option<&mut std::mem::MaybeUninit<*mut Encoder>>,
) -> Error {
    let Some(out) = out else { return NULL };
    let modules = crate::plugins::encoders();
    let Some(d) = providers(&modules, format, None).into_iter().next() else {
        out.write(ptr::null_mut());
        return Failure::Unsupported.into();
    };
    open_encoder(d, &modules, out)
}

#[unsafe(no_mangle)]
extern "C" fn heif_encoder_get_name(encoder: Option<&Encoder>) -> *const c_char {
    encoder.map_or(ptr::null(), |e| {
        if let Some(s) = &e.session {
            return s.name();
        }
        BUILTINS
            .iter()
            .find(|b| b.format == e.format)
            .map_or(ptr::null(), Descriptor::label)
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

fn providers<'a>(
    modules: &'a [std::sync::Arc<crate::plugins::Registration>],
    format: i32,
    name: Option<&CStr>,
) -> Vec<&'a Descriptor> {
    let mut v: Vec<_> = BUILTINS
        .iter()
        // Query only the matched encoders. The Linux SDK resolves each
        // runtime independently on first use.
        .filter(|d| d.matches(format, name))
        .filter(|d| match d.format {
            // SAFETY: the bridge serializes access to the x265 API. This
            // probe takes no pointers and returns no borrowed data.
            HEVC => !cfg!(heif_no_x265) && unsafe { heif_rs_x265_available() != 0 },
            // SAFETY: libaom returns a process-owned interface. The Linux
            // SDK returns null if the matching runtime is unavailable.
            AV1 => !cfg!(heif_no_aom_encoder) && unsafe { !aom_codec_av1_cx().is_null() },
            _ => true,
        })
        .chain(
            modules
                .iter()
                .filter_map(|m| m.encoder.as_ref())
                .filter(|d| d.matches(format, name)),
        )
        .collect();
    v.sort_by_key(|d| std::cmp::Reverse(d.priority));
    if cfg!(feature = "bundled-plugins") {
        // Match the packaging profile's one entry per (codec, id). Stable
        // priority ordering keeps the built-in adapter on ties.
        let mut seen = std::collections::HashSet::new();
        v.retain(|d| seen.insert((d.format, d.id.as_ref())));
    }
    v
}
