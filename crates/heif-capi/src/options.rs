// SPDX-License-Identifier: LGPL-3.0-or-later
//! Layout from heif_color.h and heif_decoding.h, libheif 1.23.7.
use super::{Error, NULL, UNSUPPORTED, error, heif_error_success};
use heif_core::Nclx;
use heif_pixels::Background;
use std::ffi::{CStr, c_char, c_int, c_void};
use std::ptr::{self, addr_of, addr_of_mut};

#[repr(C)]
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Color {
    pub(super) version: u8,
    pub(super) down: c_int,
    pub(super) up: c_int,
    pub(super) only_preferred: u8,
}

pub(super) const COLOR: Color = Color {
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
                // Only the standalone initializer follows HAVE_LIBSHARPYUV.
                // Nested encoding and decoding defaults still use average.
                down: if cfg!(heif_sharpyuv) { 3 } else { 2 },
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
    pub(super) color_conversion_options_ext: *mut ColorExt,
    pub(super) ignore_sequence_editlist: c_int,
    pub(super) output_image_nclx_profile: *mut Profile,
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

#[repr(C)]
pub(super) struct ColorExt {
    pub(super) version: u8,
    pub(super) alpha_composition_mode: c_int,
    pub(super) background_red: u16,
    pub(super) background_green: u16,
    pub(super) background_blue: u16,
    pub(super) secondary_background_red: u16,
    pub(super) secondary_background_green: u16,
    pub(super) secondary_background_blue: u16,
    pub(super) checkerboard_square_size: u16,
}

impl Default for ColorExt {
    fn default() -> Self {
        Self {
            version: 1,
            alpha_composition_mode: 0,
            background_red: 0xffff,
            background_green: 0xffff,
            background_blue: 0xffff,
            secondary_background_red: 0xcccc,
            secondary_background_green: 0xcccc,
            secondary_background_blue: 0xcccc,
            checkerboard_square_size: 16,
        }
    }
}

#[unsafe(no_mangle)]
extern "C" fn heif_color_conversion_options_ext_alloc() -> *mut ColorExt {
    Box::into_raw(Box::default())
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_color_conversion_options_ext_copy(
    dst: *mut ColorExt,
    src: *const ColorExt,
) {
    if dst.is_null() || src.is_null() || ptr::eq(dst, src) {
        return;
    }
    // SAFETY: the two objects have at least the version byte. Copy only
    // their common v1 fields, preserving the destination version.
    unsafe {
        if (*dst).version.min((*src).version) == 1 {
            macro_rules! copy {
                ($($field:ident),+) => {
                    $(ptr::copy(addr_of!((*src).$field),addr_of_mut!((*dst).$field),1);)+
                };
            }
            copy!(
                alpha_composition_mode,
                background_red,
                background_green,
                background_blue,
                secondary_background_red,
                secondary_background_green,
                secondary_background_blue,
                checkerboard_square_size
            );
        }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_color_conversion_options_ext_free(ext: *mut ColorExt) {
    if !ext.is_null() {
        // SAFETY: ext is an unreleased result of the matching allocator.
        drop(unsafe { Box::from_raw(ext) });
    }
}

#[repr(C)]
pub(super) struct Profile {
    pub(super) version: u8,
    pub(super) color_primaries: c_int,
    pub(super) transfer_characteristics: c_int,
    pub(super) matrix_coefficients: c_int,
    pub(super) full_range_flag: u8,
    pub(super) color_primary_red_x: f32,
    pub(super) color_primary_red_y: f32,
    pub(super) color_primary_green_x: f32,
    pub(super) color_primary_green_y: f32,
    pub(super) color_primary_blue_x: f32,
    pub(super) color_primary_blue_y: f32,
    pub(super) color_primary_white_x: f32,
    pub(super) color_primary_white_y: f32,
}

impl Default for Profile {
    fn default() -> Self {
        // SAFETY: all fields are numeric. Chromaticities are decoded-only.
        let empty = unsafe { std::mem::zeroed::<Self>() };
        Self {
            version: 1,
            color_primaries: 1,
            transfer_characteristics: 13,
            matrix_coefficients: 6,
            full_range_flag: 1,
            ..empty
        }
    }
}

#[unsafe(no_mangle)]
extern "C" fn heif_nclx_color_profile_alloc() -> *mut Profile {
    Box::into_raw(Box::default())
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_nclx_color_profile_free(profile: *mut Profile) {
    if !profile.is_null() {
        // SAFETY: profile is an unreleased result of the matching allocator.
        drop(unsafe { Box::from_raw(profile) });
    }
}

macro_rules! setter {
    ($name:ident, $field:ident, $valid:ident, $subcode:literal) => {
        #[unsafe(no_mangle)]
        unsafe extern "C" fn $name(p: *mut Profile, value: u16) -> Error {
            if p.is_null() {
                return NULL;
            }
            let valid = heif_pixels::ItemPlaneOptions::$valid(value);
            // SAFETY: caller provides writable storage for this field. Other
            // fields (especially decoded-only floats) need not be initialized.
            unsafe { (*p).$field = if valid { value.into() } else { 2 } };
            if valid {
                heif_error_success
            } else {
                // libheif's setter has no ErrorBuffer. The decoder adds context.
                error(2, $subcode, c"Unknown error")
            }
        }
    };
}
setter!(
    heif_nclx_color_profile_set_color_primaries,
    color_primaries,
    valid_primaries,
    133
);
setter!(
    heif_nclx_color_profile_set_transfer_characteristics,
    transfer_characteristics,
    valid_transfer,
    134
);
setter!(
    heif_nclx_color_profile_set_matrix_coefficients,
    matrix_coefficients,
    valid_matrix,
    135
);

// The caller can supply a C profile with uninitialized chromaticities.
// Reading fields individually also avoids referencing future extensions.
pub(crate) unsafe fn output_profile(p: *const Profile) -> Result<Option<Nclx>, Error> {
    if p.is_null() {
        return Ok(None);
    }
    let value = |v| u16::try_from(v).map_err(|_| UNSUPPORTED);
    // SAFETY: p supplies at least the five v1 input fields.
    unsafe {
        Ok(Some(Nclx {
            primaries: value((*p).color_primaries)?,
            transfer: value((*p).transfer_characteristics)?,
            matrix: value((*p).matrix_coefficients)?,
            full_range: (*p).full_range_flag != 0,
        }))
    }
}

unsafe fn background(ext: *const ColorExt) -> Result<Option<Background>, Error> {
    // SAFETY: the version byte gates the v1 fields. Read only colors
    // applicable to the selected mode.
    unsafe {
        if ext.is_null() || (*ext).version == 0 || (*ext).alpha_composition_mode == 0 {
            return Ok(None);
        }
        if !matches!((*ext).alpha_composition_mode, 1 | 2) {
            return Err(UNSUPPORTED);
        }
        let primary = [
            (*ext).background_red,
            (*ext).background_green,
            (*ext).background_blue,
        ];
        Ok(Some(if (*ext).alpha_composition_mode == 1 {
            Background::Solid(primary)
        } else {
            Background::Checkerboard {
                primary,
                secondary: [
                    (*ext).secondary_background_red,
                    (*ext).secondary_background_green,
                    (*ext).secondary_background_blue,
                ],
                square_size: (*ext).checkerboard_square_size,
            }
        }))
    }
}

// One synchronous call owns the normalized settings. No C profile or options
// pointer is retained in the context, handle or decoded result.
pub(super) struct Settings {
    pub codec_threads: i32,
    pub grid_threads: u32,
    pub grid_plugin: Option<crate::plugins::GridDecoder>,
    pub budget: Option<std::sync::Arc<crate::limits::Budget>>,
    /// Bitstream range and matrix are known only once native planes arrive.
    pub defer_rgb8_scratch: bool,
    pub grid_warnings: std::sync::atomic::AtomicUsize,
    pub color_signal: std::sync::Mutex<Option<Nclx>>,
    pub ignore_transformations: bool,
    pub convert_hdr_to_8bit: bool,
    pub strict: bool,
    pub autocorrect: bool,
    pub upsampling: i32,
    pub downsampling: i32,
    pub only_preferred: bool,
    pub passthrough: bool,
    pub profile: Option<Nclx>,
    pub background: Option<Background>,
    start: Progress,
    progress: Progress,
    end: Option<unsafe extern "C" fn(c_int, *mut c_void)>,
    cancel: Option<unsafe extern "C" fn(*mut c_void) -> c_int>,
    user: *mut c_void,
}

impl Settings {
    /// Callbacks and their user data must remain valid for this decode.
    /// Any decoder ID must be NUL-terminated. Nested option structures are
    /// borrowed only while reading the declared version of the options.
    pub(super) unsafe fn read(
        src: *const Options,
        decoder: &str,
        has_alpha: bool,
        decoder_bound: bool,
    ) -> Result<Self, Error> {
        let mut o = Options::default();
        // SAFETY: src is null or valid through its declared version.
        unsafe { heif_decoding_options_copy(&mut o, src) };
        // A plugin already selected for this item survives subsequent
        // decodes through any handle on the same document.
        if !decoder_bound && !o.decoder_id.is_null() {
            // SAFETY: C supplies a live NUL-terminated plugin identifier.
            let id = unsafe { CStr::from_ptr(o.decoder_id) };
            // Older Rust builds advertised the item fourcc as the decoder ID.
            if id.to_bytes() != decoder.as_bytes() && !(decoder == "uncompressed" && id == c"unci")
            {
                return Err(error(11, 0, c"No decoder with that ID found."));
            }
        }
        if decoder == "dav1d" && !(0..=256).contains(&o.num_codec_threads) {
            return Err(error(7, 0, c"Invalid dav1d thread count"));
        }
        // SAFETY: these pointers are null or valid inputs as described above.
        let profile = unsafe { output_profile(o.output_image_nclx_profile) }?;
        let background = if has_alpha {
            // SAFETY: the caller supplies readable fields for the chosen mode.
            unsafe { background(o.color_conversion_options_ext) }?
        } else {
            None
        };
        let c = o.color_conversion_options;
        // 1.23.7 ignores num_library_threads. The context controls Grid
        // scheduling. ignore_sequence_editlist applies only to sequence tracks.
        Ok(Self {
            codec_threads: o.num_codec_threads,
            grid_threads: 0,
            grid_plugin: None,
            budget: None,
            defer_rgb8_scratch: false,
            grid_warnings: std::sync::atomic::AtomicUsize::new(0),
            color_signal: std::sync::Mutex::new(None),
            ignore_transformations: o.ignore_transformations != 0,
            convert_hdr_to_8bit: o.convert_hdr_to_8bit != 0,
            strict: o.strict_decoding != 0,
            autocorrect: o.autocorrect_broken_input != 0,
            upsampling: c.up,
            downsampling: c.down,
            only_preferred: c.only_preferred != 0,
            passthrough: profile.is_none() && o.output_image_nclx_profile_passthrough != 0,
            profile,
            background,
            start: o.start_progress,
            progress: o.on_progress,
            end: o.end_progress,
            cancel: o.cancel_decoding,
            user: o.progress_user_data,
        })
    }

    pub(super) fn plane_options(&self) -> heif_pixels::ItemPlaneOptions {
        heif_pixels::ItemPlaneOptions {
            ignore_transformations: self.ignore_transformations,
            autocorrect: self.autocorrect,
            strict: self.strict,
        }
    }

    pub(super) fn has_callbacks(&self) -> bool {
        self.grid_plugin.is_some()
            || self.start.is_some()
            || self.progress.is_some()
            || self.end.is_some()
            || self.cancel.is_some()
    }

    pub(super) fn progress_observer(&self) -> impl heif_pixels::GridProgress + '_ {
        Callbacks {
            settings: self,
            gate: std::sync::Mutex::new(()),
        }
    }
}

struct Callbacks<'a> {
    settings: &'a Settings,
    gate: std::sync::Mutex<()>,
}

// SAFETY: the only external state is progress_user_data. Settings::read
// requires it and all callbacks to be valid for the synchronous call,
// including any scoped tile workers. Serialize their use within this decode.
// No borrowed pointer escapes the call or is dereferenced by Rust.
unsafe impl Sync for Callbacks<'_> {}

impl heif_pixels::GridProgress for Callbacks<'_> {
    fn workers(&self) -> u32 {
        self.settings.grid_threads
    }
    fn has_progress(&self) -> bool {
        self.settings.has_callbacks()
    }
    fn wants_signal(&self) -> bool {
        true
    }
    fn color_signal(&self, value: Nclx) {
        *self.settings.color_signal.lock().unwrap() = Some(value);
    }
    fn skipped_cancelled_tile(&self) {
        self.settings
            .grid_warnings
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    fn external_tile(
        &self,
        slot: usize,
        item: &heif_core::PrimaryItem<'_>,
    ) -> Option<Result<heif_pixels::PlanarImage, heif_pixels::TileFailure>> {
        Some(
            self.settings
                .grid_plugin
                .as_ref()?
                .decode(self.settings, slot, item),
        )
    }
    fn start(&self, total: usize) {
        if let Some(p) = &self.settings.grid_plugin {
            p.start();
        }
        if let Some(f) = self.settings.start {
            let _guard = self.gate.lock().unwrap();
            // SAFETY: live for this synchronous decode, see Callbacks above.
            unsafe { f(0, total as i32, self.settings.user) };
        }
    }
    fn advance(&self, completed: usize) {
        if let Some(f) = self.settings.progress {
            let _guard = self.gate.lock().unwrap();
            // SAFETY: live for this synchronous decode, see Callbacks above.
            unsafe { f(0, completed as i32, self.settings.user) };
        }
    }
    fn cancel(&self) -> bool {
        self.settings.cancel.is_some_and(|f| {
            let _guard = self.gate.lock().unwrap();
            // SAFETY: live for this synchronous decode, see Callbacks above.
            unsafe { f(self.settings.user) != 0 }
        })
    }
    fn end(&self) {
        if let Some(f) = self.settings.end {
            let _guard = self.gate.lock().unwrap();
            // SAFETY: live for this synchronous decode, see Callbacks above.
            unsafe { f(0, self.settings.user) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_real_short_prefix_and_snapshots_nested_options() {
        #[repr(C)]
        struct V1 {
            version: u8,
            ignore: u8,
            start: Progress,
            progress: Progress,
            end: Option<unsafe extern "C" fn(c_int, *mut c_void)>,
            user: *mut c_void,
        }
        let early = V1 {
            version: 1,
            ignore: 1,
            start: None,
            progress: None,
            end: None,
            user: ptr::null_mut(),
        };
        // SAFETY: only a v1 prefix is present, all callbacks are null.
        let read = unsafe { Settings::read(ptr::from_ref(&early).cast(), "dav1d", false, false) };
        let s = read.ok().unwrap();
        assert!(s.ignore_transformations);
        assert!(!s.has_callbacks() && !s.strict && !s.convert_hdr_to_8bit);
        assert_eq!((s.codec_threads, s.upsampling), (0, COLOR.up));

        let s = {
            let mut ext = ColorExt {
                alpha_composition_mode: 2,
                ..ColorExt::default()
            };
            let mut profile = Profile::default();
            let options = Options {
                color_conversion_options_ext: &mut ext,
                output_image_nclx_profile: &mut profile,
                output_image_nclx_profile_passthrough: 1,
                ..Options::default()
            };
            // SAFETY: both nested structs are live and initialized through read.
            unsafe { Settings::read(&options, "libde265", true, false) }
                .ok()
                .unwrap()
        };
        assert!(!s.passthrough);
        assert_eq!(s.profile, Some(heif_pixels::ENCODE_COLOR));
        assert_eq!(s.background, Some(Background::CHECKERBOARD));
    }
}
