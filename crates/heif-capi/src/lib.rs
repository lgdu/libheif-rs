// SPDX-License-Identifier: LGPL-3.0-or-later
//! Image, sequence and plugin C ABI for clients built against libheif 1.23.7.
//!
//! The opaque pointers are created and destroyed by this library. A C caller
//! must supply live, properly aligned objects of the indicated kind and
//! writable storage for out parameters. Mutations and destruction require
//! exclusive access. No-copy input must remain readable and immutable while
//! the context or any of its handles can still use it.
//!
//! Enum arguments are integers, not Rust enums: foreign callers may supply
//! unrecognized values. Never let a decoding panic unwind into a C client.

mod annotations;
mod auxiliary;
mod brands;
mod capture;
mod composite;
mod container;
mod context;
mod decode;
mod encode;
mod encoder;
mod ffi;
#[cfg(test)]
mod guard_tests;
mod ids;
mod image;
#[cfg(all(
    test,
    target_pointer_width = "64",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
mod layout;
mod limits;
mod metadata;
mod options;
mod plugins;
mod profiles;
mod reader;
mod relations;
mod sequence;
mod warnings;

use std::ffi::{CStr, c_char, c_int};
use std::panic::{AssertUnwindSafe, catch_unwind};

#[repr(C)]
#[derive(Clone, Copy)]
struct Error {
    code: c_int,
    subcode: c_int,
    message: *const c_char,
}

// SAFETY: exported static errors use immutable process-lifetime strings.
// Image-owned messages are only handed out by value, never stored in a static.
unsafe impl Sync for Error {}

const fn error(code: c_int, subcode: c_int, message: &'static CStr) -> Error {
    Error {
        code,
        subcode,
        message: message.as_ptr(),
    }
}

#[unsafe(no_mangle)]
static heif_error_success: Error = error(0, 0, c"Success");

// heif_plugin.h declares these objects writable. The Rust implementation
// never reads caller-modifiable storage, including when reporting errors.
#[cfg(feature = "header-exports")]
#[unsafe(no_mangle)]
static mut heif_error_ok: Error = error(0, 0, c"Success");
#[cfg(feature = "header-exports")]
#[unsafe(no_mangle)]
static mut heif_error_unsupported_parameter: Error =
    error(5, 2005, c"Unsupported encoder parameter");
#[cfg(feature = "header-exports")]
#[unsafe(no_mangle)]
static mut heif_error_invalid_parameter_value: Error = error(5, 2006, c"Invalid parameter value");

const NULL: Error = error(5, 2001, c"Null pointer argument");
const UNSUPPORTED: Error = error(4, 0, c"Unsupported feature");
const ALLOCATION: Error = error(6, 0, c"Memory allocation failed");

#[derive(Debug)]
enum Failure {
    Unsupported,
    Invalid,
    Truncated,
    NoPrimary,
    NoFileType,
    NoPrimaryBox,
    MixedGrid,
    GridComponents,
    GridSignals,
    GridPlugin,
    ImageSize,
    NoItem,
    MissingReference,
    Decode,
    Limit,
    Memory,
    UnsupportedFeature,
    EssentialProperty,
    Conversion,
    Cancelled,
    Signal(c_int),
}

impl From<Failure> for Error {
    fn from(failure: Failure) -> Error {
        match failure {
            Failure::Unsupported => error(3, 0, c"Unsupported file type"),
            Failure::NoFileType => error(2, 102, c"Missing file type box"),
            Failure::NoPrimaryBox => error(2, 107, c"Missing primary item box"),
            Failure::ImageSize => error(2, 129, c"Invalid image size"),
            Failure::GridComponents => error(2, 118, c"Inconsistent grid components"),
            Failure::MixedGrid => error(2, 127, c"Inconsistent grid chroma"),
            Failure::Invalid => error(2, 0, c"Invalid input"),
            Failure::Truncated => error(2, 100, c"Unexpected end of data"),
            Failure::NoPrimary => error(2, 124, c"No primary image"),
            Failure::NoItem => error(5, 2000, c"Nonexisting item referenced"),
            Failure::MissingReference => error(2, 2000, c"Invalid image reference"),
            Failure::Decode | Failure::GridPlugin => error(7, 0, c"Decoding failed"),
            Failure::Limit => error(6, 1000, c"Security limit exceeded"),
            Failure::Memory => ALLOCATION,
            Failure::UnsupportedFeature | Failure::GridSignals => UNSUPPORTED,
            Failure::EssentialProperty => error(4, 3007, c"Unsupported essential property"),
            Failure::Conversion => error(4, 3003, c"Unsupported color conversion"),
            Failure::Signal(subcode) => error(
                2,
                subcode,
                match subcode {
                    133 => c"Invalid input: Unknown NCLX color primaries: Unknown error",
                    134 => c"Invalid input: Unknown NCLX transfer characteristics: Unknown error",
                    135 => c"Invalid input: Unknown NCLX matrix coefficients: Unknown error",
                    _ => c"Unknown error",
                },
            ),
            Failure::Cancelled => error(12, 0, c"Decoding cancelled"),
        }
    }
}

fn guarded(f: impl FnOnce() -> Result<(), Error>) -> Error {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(Ok(())) => heif_error_success,
        Ok(Err(e)) => e,
        Err(e)
            if e.is::<std::alloc::LayoutError>() || e.is::<std::collections::TryReserveError>() =>
        {
            ALLOCATION
        }
        Err(_) => error(5, 0, c"Internal error"),
    }
}

#[unsafe(no_mangle)]
extern "C" fn heif_get_version() -> *const c_char {
    c"1.23.7".as_ptr()
}

#[unsafe(no_mangle)]
extern "C" fn heif_get_version_number() -> u32 {
    u32::from_be_bytes([1, 23, 7, 0])
}

#[unsafe(no_mangle)]
extern "C" fn heif_get_version_number_major() -> c_int {
    1
}

#[unsafe(no_mangle)]
extern "C" fn heif_get_version_number_minor() -> c_int {
    23
}

#[unsafe(no_mangle)]
extern "C" fn heif_get_version_number_maintenance() -> c_int {
    7
}

#[repr(C)]
struct InitParams {
    version: c_int,
}

#[unsafe(no_mangle)]
extern "C" fn heif_init(_params: *mut InitParams) -> Error {
    guarded(|| plugins::initialize(true))
}

#[unsafe(no_mangle)]
extern "C" fn heif_deinit() {
    plugins::deinitialize()
}

#[unsafe(no_mangle)]
extern "C" fn heif_have_decoder_for_format(format: c_int) -> c_int {
    plugins::ensure_initialized();
    i32::from(builtin_decoder(format) || plugins::available(format))
}

pub(crate) fn builtin_decoder(format: i32) -> bool {
    match format {
        1 => !cfg!(heif_no_libde265),
        4 => !cfg!(heif_no_dav1d),
        8 => true,
        _ => false,
    }
}
