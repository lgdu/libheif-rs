// SPDX-License-Identifier: LGPL-3.0-or-later
//! Parameter descriptors are public in heif_plugin.h. Keep the union arms,
//! defaults and list order observable by clients using that header.
use super::*;

pub(crate) const INTEGER: i32 = 1;
pub(crate) const BOOLEAN: i32 = 2;
pub(crate) const STRING: i32 = 3;

#[repr(C)]
pub(crate) struct Parameter {
    version: i32,
    pub(crate) name: *const c_char,
    pub(crate) kind: i32,
    data: Data,
}

// Public plugin tables may end at the v1 prefix. Only descriptors which
// advertise version 2 or later provide a has_default field.
#[repr(C)]
struct Record {
    prefix: Parameter,
    has_default: i32,
}

#[repr(C)]
union Data {
    integer: Integer,
    boolean: Boolean,
    string: Text,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Integer {
    default_value: i32,
    have_minimum_maximum: u8,
    minimum: i32,
    maximum: i32,
    valid_values: *const i32,
    num_valid_values: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Boolean {
    default_value: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Text {
    default_value: *const c_char,
    valid_values: *const *const c_char,
}

struct Strings<const N: usize>([*const c_char; N]);
// SAFETY: entries are immutable static literals followed by a null terminator.
unsafe impl<const N: usize> Sync for Strings<N> {}

macro_rules! strings {
    ($($s:literal),+) => { Strings([$($s.as_ptr(),)+ ptr::null()]) };
}
static CHROMA: Strings<4> = strings!(c"420", c"422", c"444");
static PRESETS: Strings<11> = strings!(
    c"ultrafast",
    c"superfast",
    c"veryfast",
    c"faster",
    c"fast",
    c"medium",
    c"slow",
    c"slower",
    c"veryslow",
    c"placebo"
);
static X265_TUNES: Strings<5> = strings!(c"psnr", c"ssim", c"grain", c"fastdecode");
static AOM_TUNES: Strings<5> = strings!(c"auto", c"psnr", c"ssim", c"iq");

impl Record {
    fn new(name: &'static CStr, kind: i32, data: Data) -> Self {
        Self {
            prefix: Parameter {
                version: 2,
                name: name.as_ptr(),
                kind,
                data,
            },
            has_default: 1,
        }
    }

    fn optional(mut self) -> Self {
        self.has_default = 0;
        self
    }
}

impl Parameter {
    fn integer(&self) -> Result<&Integer, Error> {
        if self.kind != INTEGER {
            return Err(UNKNOWN);
        }
        // SAFETY: the parameter type discriminates the heif_plugin.h union.
        Ok(unsafe { &self.data.integer })
    }

    fn validate_integer(&self, value: i32) -> Result<(), Error> {
        let limits = self.integer()?;
        if limits.have_minimum_maximum != 0 && !(limits.minimum..=limits.maximum).contains(&value) {
            return Err(INVALID);
        }
        if limits.num_valid_values > 0 {
            let count = limits.num_valid_values as usize;
            if limits.valid_values.is_null() || count > isize::MAX as usize / size_of::<i32>() {
                return Err(INVALID);
            }
            // SAFETY: the plugin provides count readable integers for the
            // lifetime of this immutable parameter descriptor.
            let choices = unsafe { std::slice::from_raw_parts(limits.valid_values, count) };
            if !choices.contains(&value) {
                return Err(INVALID);
            }
        }
        Ok(())
    }

    pub(super) fn range(&self) -> Result<(i32, i32), Error> {
        let limits = self.integer()?;
        // Every built-in integer uses continuous limits.
        Ok((limits.minimum, limits.maximum))
    }

    fn strings(&self) -> Result<*const *const c_char, Error> {
        if self.kind != STRING {
            return Err(UNKNOWN);
        }
        // SAFETY: the parameter type discriminates the heif_plugin.h union.
        Ok(unsafe { self.data.string.valid_values })
    }

    pub(super) fn choice(&'static self, value: &str) -> Result<&'static str, Error> {
        let mut choices = self.strings()?;
        // A descriptor may advertise a default without installing a setter
        // or a list of allowed strings (mask and uncompressed).
        if choices.is_null() {
            return Err(UNKNOWN);
        }
        // SAFETY: our built-in choices consist of static C strings followed
        // by a null pointer. The returned string borrows from this table.
        unsafe {
            while !(*choices).is_null() {
                let choice = CStr::from_ptr(*choices);
                if choice.to_bytes() == value.as_bytes() {
                    return choice.to_str().map_err(|_| INVALID);
                }
                choices = choices.add(1);
            }
        }
        Err(INVALID)
    }
}

fn integer(name: &'static CStr, default_value: i32, minimum: i32, maximum: i32) -> Record {
    Record::new(
        name,
        INTEGER,
        Data {
            integer: Integer {
                default_value,
                have_minimum_maximum: 1,
                minimum,
                maximum,
                valid_values: ptr::null(),
                num_valid_values: 0,
            },
        },
    )
}

fn boolean(name: &'static CStr, default: bool) -> Record {
    Record::new(
        name,
        BOOLEAN,
        Data {
            boolean: Boolean {
                default_value: i32::from(default),
            },
        },
    )
}

fn string<const N: usize>(
    name: &'static CStr,
    default: &'static CStr,
    choices: &'static Strings<N>,
) -> Record {
    Record::new(
        name,
        STRING,
        Data {
            string: Text {
                default_value: default.as_ptr(),
                valid_values: choices.0.as_ptr(),
            },
        },
    )
}

pub(super) struct Table {
    records: Box<[Record]>,
    ptrs: Box<[*const Parameter]>,
}
// SAFETY: every pointer refers to a boxed record (stable across moves), or
// immutable static storage, or null. No entries change after construction.
unsafe impl Send for Table {}
// SAFETY: callers only borrow the completed table and const pointers into it.
unsafe impl Sync for Table {}

impl Table {
    fn new<const N: usize>(items: [Record; N]) -> Self {
        let records: Box<[Record]> = Box::new(items);
        let ptrs = records
            .iter()
            .map(|r| ptr::from_ref(r).cast::<Parameter>())
            .chain([ptr::null()])
            .collect();
        Self { records, ptrs }
    }

    pub(super) fn find(&'static self, name: &str) -> Option<&'static Parameter> {
        self.records.iter().map(|r| &r.prefix).find(|p| {
            // SAFETY: every name is an immutable static C string.
            unsafe { CStr::from_ptr(p.name) }.to_bytes() == name.as_bytes()
        })
    }
}

// libheif uses hardware_concurrency, which on glibc counts online CPUs
// irrespective of process affinity or cgroup quotas.
pub(super) fn aom_threads() -> i32 {
    static THREADS: LazyLock<i32> = LazyLock::new(|| {
        #[cfg(all(target_os = "linux", target_env = "gnu"))]
        let n = {
            unsafe extern "C" {
                fn get_nprocs() -> i32;
            }
            // SAFETY: no parameters or memory preconditions.
            unsafe { get_nprocs() }
        };
        #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
        let n = std::thread::available_parallelism().map_or(0, |v| v.get() as i32);
        if n <= 0 { 4 } else { n.min(64) }
    });
    *THREADS
}

pub(super) static STORAGE: LazyLock<Table> = LazyLock::new(|| {
    Table::new([Record::new(
        c"interleave",
        STRING,
        Data {
            string: Text {
                default_value: c"planar".as_ptr(),
                valid_values: ptr::null(),
            },
        },
    )])
});
pub(super) static X265: LazyLock<Table> = LazyLock::new(|| {
    Table::new([
        integer(c"quality", 50, 0, 100),
        boolean(c"lossless", false),
        string(c"preset", c"slow", &PRESETS),
        string(c"tune", c"ssim", &X265_TUNES),
        integer(c"tu-intra-depth", 2, 1, 4),
        integer(c"complexity", 50, 0, 100).optional(),
        string(c"chroma", c"420", &CHROMA),
    ])
});

pub(super) static AOM: LazyLock<Table> = LazyLock::new(|| {
    // SAFETY: linked libaom returns its packed major/minor/patch version.
    let major = unsafe { aom_codec_version() } >> 16;
    Table::new([
        boolean(c"realtime", false),
        integer(c"speed", 6, 0, if major >= 3 { 9 } else { 8 }),
        integer(c"threads", aom_threads(), 1, 64),
        integer(c"quality", 50, 0, 100),
        boolean(c"lossless", false),
        string(c"chroma", c"420", &CHROMA),
        string(c"tune", c"auto", &AOM_TUNES),
        integer(c"min-q", 0, 0, 63),
        integer(c"max-q", 63, 0, 63),
        integer(c"alpha-quality", 0, 0, 100).optional(),
        integer(c"alpha-min-q", 0, 0, 63).optional(),
        integer(c"alpha-max-q", 0, 0, 63).optional(),
        boolean(c"lossless-alpha", false),
        boolean(c"auto-tiles", false),
        boolean(c"enable-intrabc", true),
    ])
});

#[unsafe(no_mangle)]
extern "C" fn heif_encoder_list_parameters(e: Option<&Encoder>) -> *const *const Parameter {
    e.map_or(ptr::null(), |e| {
        e.session
            .as_ref()
            .map_or_else(|| e.table().ptrs.as_ptr(), |s| s.list().cast())
    })
}

#[unsafe(no_mangle)]
extern "C" fn heif_encoder_parameter_get_name(p: Option<&Parameter>) -> *const c_char {
    p.map_or(ptr::null(), |p| p.name)
}

#[unsafe(no_mangle)]
extern "C" fn heif_encoder_parameter_get_type(p: Option<&Parameter>) -> i32 {
    p.map_or(0, |p| p.kind)
}

impl Encoder {
    fn matching<'a>(&'a self, name: &'a str) -> impl Iterator<Item = *const Parameter> + 'a {
        let mut list = heif_encoder_list_parameters(Some(self));
        std::iter::from_fn(move || {
            if list.is_null() {
                return None;
            }
            // SAFETY: the plugin supplies a null-terminated array of
            // descriptors and names kept alive by the encoder session.
            unsafe {
                loop {
                    let raw = *list;
                    let p = raw.as_ref()?;
                    list = list.add(1);
                    if !p.name.is_null() && CStr::from_ptr(p.name).to_bytes() == name.as_bytes() {
                        return Some(raw);
                    }
                }
            }
        })
    }

    pub(super) fn parameter(&self, name: &str) -> Option<&Parameter> {
        let raw = self.matching(name).next()?;
        // SAFETY: descriptors are borrowed for at most this session.
        unsafe { raw.as_ref() }
    }

    pub(super) fn check_integer(&self, name: &str, value: i32) -> Result<(), Error> {
        // Unlisted private keys still go to the plugin. Each matching
        // declaration constrains the value, even if names are repeated.
        for raw in self.matching(name) {
            // SAFETY: matching yields live descriptors through their v1 prefix.
            unsafe { &*raw }.validate_integer(value)?;
        }
        Ok(())
    }
}

unsafe fn lookup(e: Option<&Encoder>, name: *const c_char) -> Option<&Parameter> {
    // SAFETY: incoming names must be terminated for the duration of this call.
    e?.parameter(unsafe { text(name) }.ok()?)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_encoder_has_default(e: Option<&Encoder>, name: *const c_char) -> i32 {
    // SAFETY: incoming name is a C string or null.
    let (Some(enc), Ok(key)) = (e, unsafe { text(name) }) else {
        return 0;
    };
    let Some(raw) = enc.matching(key).next() else {
        return 0;
    };
    // SAFETY: keep the original table pointer. A v1 record ends after
    // the union. Its default is always present.
    unsafe {
        if (*raw).version < 2 {
            1
        } else {
            (*raw.cast::<Record>()).has_default
        }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_encoder_parameter_get_valid_integer_values(
    p: Option<&Parameter>,
    have_min: *mut i32,
    have_max: *mut i32,
    minimum: *mut i32,
    maximum: *mut i32,
    count: *mut i32,
    values: *mut *const i32,
) -> Error {
    guarded(|| {
        let limits = p.ok_or(UNKNOWN)?.integer()?;
        let store = |out: *mut i32, value| {
            if !out.is_null() {
                // SAFETY: each non-null output is a writable integer slot.
                unsafe { out.write(value) }
            }
        };
        // A public plugin descriptor can specify a range, a discrete list
        // or neither. Do not overwrite outputs for absent limits.
        let limited = i32::from(limits.have_minimum_maximum);
        if limited != 0 {
            store(minimum, limits.minimum);
            store(maximum, limits.maximum);
        }
        store(have_min, limited);
        store(have_max, limited);
        if limits.num_valid_values > 0 && !values.is_null() {
            // SAFETY: the caller provides a writable array-pointer slot.
            unsafe { values.write(limits.valid_values) }
        }
        store(count, limits.num_valid_values);
        Ok(())
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_encoder_parameter_get_valid_integer_range(
    p: Option<&Parameter>,
    limited: *mut i32,
    minimum: *mut i32,
    maximum: *mut i32,
) -> Error {
    // SAFETY: the legacy API uses one flag for both endpoints.
    unsafe {
        heif_encoder_parameter_get_valid_integer_values(
            p,
            limited,
            ptr::null_mut(),
            minimum,
            maximum,
            ptr::null_mut(),
            ptr::null_mut(),
        )
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_encoder_parameter_get_valid_string_values(
    p: Option<&Parameter>,
    out: *mut *const *const c_char,
) -> Error {
    guarded(|| {
        let choices = p.ok_or(UNKNOWN)?.strings()?;
        if !out.is_null() {
            // SAFETY: the caller provides a writable array-pointer slot.
            unsafe { out.write(choices) }
        }
        Ok(())
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_encoder_parameter_integer_valid_values(
    e: Option<&Encoder>,
    name: *const c_char,
    have_min: *mut i32,
    have_max: *mut i32,
    minimum: *mut i32,
    maximum: *mut i32,
    count: *mut i32,
    values: *mut *const i32,
) -> Error {
    // SAFETY: by-name queries forward the same output pointers unchanged.
    unsafe {
        heif_encoder_parameter_get_valid_integer_values(
            lookup(e, name),
            have_min,
            have_max,
            minimum,
            maximum,
            count,
            values,
        )
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_encoder_parameter_integer_valid_range(
    e: Option<&Encoder>,
    name: *const c_char,
    limited: *mut i32,
    minimum: *mut i32,
    maximum: *mut i32,
) -> Error {
    // SAFETY: by-name queries forward the same output pointers unchanged.
    unsafe {
        heif_encoder_parameter_get_valid_integer_range(lookup(e, name), limited, minimum, maximum)
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_encoder_parameter_string_valid_values(
    e: Option<&Encoder>,
    name: *const c_char,
    out: *mut *const *const c_char,
) -> Error {
    // SAFETY: by-name queries forward the same output pointer unchanged.
    unsafe { heif_encoder_parameter_get_valid_string_values(lookup(e, name), out) }
}

#[cfg(all(
    target_pointer_width = "64",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
#[test]
fn public_parameter_layout() {
    use crate::layout::check;
    use std::mem::{align_of, offset_of, size_of};
    check(
        "heif_encoder_parameter",
        size_of::<Record>(),
        align_of::<Record>(),
        None,
    );
    macro_rules! field {
        ($name:literal, $ty:ty, $($path:tt)+) => {
            check(
                concat!("heif_encoder_parameter.", $name),
                size_of::<$ty>(),
                align_of::<$ty>(),
                Some(offset_of!(Record, prefix.$($path)+)),
            );
        };
    }
    field!("version", i32, version);
    field!("name", *const c_char, name);
    field!("type", i32, kind);
    check(
        "heif_encoder_parameter.has_default",
        size_of::<i32>(),
        align_of::<i32>(),
        Some(offset_of!(Record, has_default)),
    );
    field!("integer", Integer, data.integer);
    field!("integer.default_value", i32, data.integer.default_value);
    field!(
        "integer.have_minimum_maximum",
        u8,
        data.integer.have_minimum_maximum
    );
    field!("integer.minimum", i32, data.integer.minimum);
    field!("integer.maximum", i32, data.integer.maximum);
    field!(
        "integer.valid_values",
        *const i32,
        data.integer.valid_values
    );
    field!(
        "integer.num_valid_values",
        i32,
        data.integer.num_valid_values
    );
    field!("string", Text, data.string);
    field!(
        "string.default_value",
        *const c_char,
        data.string.default_value
    );
    field!(
        "string.valid_values",
        *const *const c_char,
        data.string.valid_values
    );
    field!("boolean", Boolean, data.boolean);
    field!("boolean.default_value", i32, data.boolean.default_value);
}
