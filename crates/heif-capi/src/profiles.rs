// SPDX-License-Identifier: LGPL-3.0-or-later
//! Handle queries read associated properties. Images own an independent
//! snapshot, including the ICC bytes and the decoded (possibly converted)
//! NCLX. See libheif 1.23.7 heif_color.cc and nclx.cc.
use crate::{
    ALLOCATION, Error, Failure, NULL, context::Handle, error, guarded, image::Image,
    options::Profile,
};
use heif_core::{BoxView, ImageIndex, Nclx};
use heif_pixels::ItemPlaneOptions;
use std::{
    ffi::{c_int, c_void},
    ops::Range,
    ptr,
};

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct ContentLight {
    pub(crate) max_content_light_level: u16,
    pub(crate) max_pic_average_light_level: u16,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct Mastering {
    pub(crate) display_primaries_x: [u16; 3],
    pub(crate) display_primaries_y: [u16; 3],
    pub(crate) white_point_x: u16,
    pub(crate) white_point_y: u16,
    pub(crate) max_display_mastering_luminance: u32,
    pub(crate) min_display_mastering_luminance: u32,
}

#[repr(C)]
#[derive(Default)]
pub(crate) struct DecodedMastering {
    pub(crate) display_primaries_x: [f32; 3],
    pub(crate) display_primaries_y: [f32; 3],
    pub(crate) white_point_x: f32,
    pub(crate) white_point_y: f32,
    pub(crate) max_display_mastering_luminance: f64,
    pub(crate) min_display_mastering_luminance: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct Ambient {
    pub(crate) ambient_illumination: u32,
    pub(crate) ambient_light_x: u16,
    pub(crate) ambient_light_y: u16,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Display {
    pub(crate) clli: Option<ContentLight>,
    pub(crate) mdcv: Option<Mastering>,
    pub(crate) amve: Option<Ambient>,
    pub(crate) ndwt: Option<u32>,
    pub(crate) pasp: Option<(u32, u32)>,
}

#[derive(Clone, Default)]
pub(crate) struct Profiles<B = Vec<u8>> {
    pub(crate) nclx: Option<Nclx>,
    pub(crate) icc: Option<(u32, B)>,
    pub(crate) display: Display,
}

const UNDEFINED: Nclx = Nclx {
    primaries: 2,
    transfer: 2,
    matrix: 2,
    full_range: true,
};
const NO_PROFILE: Error = error(10, 0, c"Color profile does not exist: Unspecified");

impl Display {
    pub(super) fn read_field(&mut self, kind: &[u8; 4], data: &[u8]) {
        let mut tags = Profiles {
            display: *self,
            ..Default::default()
        };
        tags.read(kind, data);
        *self = tags.display;
    }
}

impl<'a> Profiles<&'a [u8]> {
    pub(crate) fn read(&mut self, kind: &[u8; 4], b: &'a [u8]) {
        // Only consume fixed-width fields when all of them are present.
        let short = |i: usize| u16::from_be_bytes([b[i], b[i + 1]]);
        let word = |i: usize| u32::from_be_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        match kind {
            b"colr" if b.len() >= 11 && b.starts_with(b"nclx") => {
                let p = Nclx {
                    primaries: short(4),
                    transfer: short(6),
                    matrix: short(8),
                    full_range: b[10] & 128 != 0,
                };
                self.nclx = (p != UNDEFINED).then_some(p);
            }
            b"colr" if b.starts_with(b"rICC") || b.starts_with(b"prof") => {
                self.icc = Some((word(0), &b[4..]));
            }
            b"clli" if self.display.clli.is_none() && b.len() >= 4 => {
                self.display.clli = Some(ContentLight {
                    max_content_light_level: short(0),
                    max_pic_average_light_level: short(2),
                });
            }
            b"mdcv" if self.display.mdcv.is_none() && b.len() >= 24 => {
                self.display.mdcv = Some(Mastering {
                    display_primaries_x: [short(0), short(4), short(8)],
                    display_primaries_y: [short(2), short(6), short(10)],
                    white_point_x: short(12),
                    white_point_y: short(14),
                    max_display_mastering_luminance: word(16),
                    min_display_mastering_luminance: word(20),
                });
            }
            b"amve" if self.display.amve.is_none() && b.len() >= 8 => {
                self.display.amve = Some(Ambient {
                    ambient_illumination: word(0),
                    ambient_light_x: short(4),
                    ambient_light_y: short(6),
                });
            }
            b"ndwt" if self.display.ndwt.is_none() && b.len() >= 8 && b[0] == 0 => {
                self.display.ndwt = Some(word(4))
            }
            b"pasp" if self.display.pasp.is_none() && b.len() >= 8 => {
                self.display.pasp = Some((word(0), word(4)))
            }
            _ => (),
        }
    }

    fn associated(properties: &[BoxView<'a>]) -> Self {
        let mut tags = Self::default();
        for prop in properties {
            tags.read(&prop.kind, prop.payload);
        }
        tags
    }

    fn kind(&self) -> u32 {
        if let Some((kind, _)) = self.icc {
            kind
        } else if self.nclx.is_some() {
            u32::from_be_bytes(*b"nclx")
        } else {
            0
        }
    }
}

impl Handle {
    pub(crate) fn profiles(&self) -> Profiles<&[u8]> {
        let cached = self.profile_cache.get_or_init(|| {
            let Ok(index) = ImageIndex::parse(self.bytes()) else {
                return Profiles::default();
            };
            let properties = index
                .associated_properties(self.info.id)
                .unwrap_or_default();
            self.parse_profiles(&index, &properties)
        });
        Profiles {
            display: self.settings().display(self.info.id, cached.display),
            nclx: cached.nclx,
            icc: cached.icc.as_ref().and_then(|(kind, range)| {
                self.bytes().get(range.clone()).map(|bytes| (*kind, bytes))
            }),
        }
    }

    pub(crate) fn parse_profiles<'a>(
        &self,
        index: &ImageIndex<'a>,
        properties: &[BoxView<'a>],
    ) -> Profiles<Range<usize>> {
        let data = self.bytes();
        let id = self.info.id;
        let mut props = Profiles::associated(properties);
        // libheif context.cc inherits only missing color profiles from
        // the first tile. An ICC and an NCLX may coexist on the result.
        if index.item(id).is_some_and(|item| &item.kind == b"grid")
            && (props.nclx.is_none() || props.icc.is_none())
        {
            if let Some(tile) = index
                .references()
                .find(|r| r.from == id && &r.kind == b"dimg")
            {
                let fallback =
                    Profiles::associated(&index.associated_properties(tile.to).unwrap_or_default());
                props.nclx = props.nclx.or(fallback.nclx);
                props.icc = props.icc.or(fallback.icc);
            }
        }
        // Property offsets are relative to ipco. Cache the absolute range
        // in the immutable document instead of copying ICC data for each
        // handle or retaining self-referential pointers.
        Profiles {
            display: props.display,
            nclx: props.nclx,
            icc: props.icc.and_then(|(kind, bytes)| {
                let start = (bytes.as_ptr() as usize).checked_sub(data.as_ptr() as usize)?;
                Some((kind, start..start.checked_add(bytes.len())?))
            }),
        }
    }
}

impl Image {
    fn profiles(&self) -> Profiles<&[u8]> {
        Profiles {
            display: self.profiles.display,
            nclx: self.profiles.nclx,
            icc: self
                .profiles
                .icc
                .as_ref()
                .map(|(kind, d)| (*kind, d.as_slice())),
        }
    }

    pub(crate) fn set_profiles(&mut self, h: &Handle) -> Result<(), Error> {
        let source = h.profiles();
        let profile = &mut self.profiles;
        profile.display = source.display;
        // Presence in the item is independent of both values being zero.
        // In the decoded image an all-zero clli denotes no content-light info.
        profile.display.clli = profile
            .display
            .clli
            .filter(|c| c.max_content_light_level != 0 || c.max_pic_average_light_level != 0);
        if let Some((kind, bytes)) = source.icc {
            let mut owned = Vec::new();
            owned
                .try_reserve_exact(bytes.len())
                .map_err(|_| ALLOCATION)?;
            owned.extend_from_slice(bytes);
            profile.icc = Some((kind, owned));
        }
        if profile.nclx == Some(UNDEFINED) {
            profile.nclx = None;
        }
        Ok(())
    }
}

fn nclx_profile(c: Nclx) -> Result<Profile, Error> {
    if !ItemPlaneOptions::valid_primaries(c.primaries) {
        return Err(Failure::Signal(133).into());
    }
    if !ItemPlaneOptions::valid_transfer(c.transfer) {
        return Err(Failure::Signal(134).into());
    }
    if !ItemPlaneOptions::valid_matrix(c.matrix) {
        return Err(Failure::Signal(135).into());
    }
    // H.273 chromaticities in R,G,B,W order, using libheif's rounded
    // white point for ST 428-1. Unspecified primaries report zeroes.
    let [rx, ry, gx, gy, bx, by, wx, wy] = match c.primaries {
        1 => [0.64, 0.33, 0.3, 0.6, 0.15, 0.06, 0.3127, 0.329],
        4 => [0.67, 0.33, 0.21, 0.71, 0.14, 0.08, 0.31, 0.316],
        5 => [0.64, 0.33, 0.29, 0.6, 0.15, 0.06, 0.3127, 0.329],
        6 | 7 => [0.63, 0.34, 0.31, 0.595, 0.155, 0.07, 0.3127, 0.329],
        8 => [0.681, 0.319, 0.243, 0.692, 0.145, 0.049, 0.31, 0.316],
        9 => [0.708, 0.292, 0.17, 0.797, 0.131, 0.046, 0.3127, 0.329],
        10 => [1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.333333, 0.33333],
        11 => [0.68, 0.32, 0.265, 0.69, 0.15, 0.06, 0.314, 0.351],
        12 => [0.68, 0.32, 0.265, 0.69, 0.15, 0.06, 0.3127, 0.329],
        22 => [0.63, 0.34, 0.295, 0.605, 0.155, 0.077, 0.3127, 0.329],
        _ => [0.0; 8],
    };
    Ok(Profile {
        version: 1,
        color_primaries: c.primaries.into(),
        transfer_characteristics: c.transfer.into(),
        matrix_coefficients: c.matrix.into(),
        full_range_flag: c.full_range.into(),
        color_primary_red_x: rx,
        color_primary_red_y: ry,
        color_primary_green_x: gx,
        color_primary_green_y: gy,
        color_primary_blue_x: bx,
        color_primary_blue_y: by,
        color_primary_white_x: wx,
        color_primary_white_y: wy,
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_mastering_display_colour_volume_decode(
    input: *const Mastering,
    out: *mut DecodedMastering,
) -> Error {
    guarded(|| {
        if out.is_null() {
            return Err(NULL);
        }
        // SAFETY: Caller supplies a readable mastering volume.
        let m = unsafe { input.as_ref() }.ok_or(NULL)?;
        let scaled = |x: u16, max| {
            if (5..=max).contains(&x) {
                (f64::from(x) * 0.00002) as f32
            } else {
                0.0
            }
        };
        let luminance = |value: u32, min, max| {
            if (min..=max).contains(&value) {
                f64::from(value) * 0.0001
            } else {
                0.0
            }
        };
        let data = DecodedMastering {
            display_primaries_x: m.display_primaries_x.map(|v| scaled(v, 37000)),
            display_primaries_y: m.display_primaries_y.map(|v| scaled(v, 42000)),
            white_point_x: scaled(m.white_point_x, 37000),
            white_point_y: scaled(m.white_point_y, 42000),
            max_display_mastering_luminance: luminance(
                m.max_display_mastering_luminance,
                50000,
                100000000,
            ),
            min_display_mastering_luminance: luminance(m.min_display_mastering_luminance, 1, 50000),
        };
        // SAFETY: Caller supplies a writable output of matching size.
        unsafe { out.write(data) };
        Ok(())
    })
}

// All pointers below are borrowed for the duration of a single C call.
// ICC is copied to caller storage. NCLX is always returned independently
// allocated, and must be released by heif_nclx_color_profile_free.
macro_rules! profile_api {
    ($source:ty, $kind:ident, $size:ident, $raw:ident, $nclx:ident) => {
        #[unsafe(no_mangle)]
        unsafe extern "C" fn $kind(src: *const $source) -> u32 {
            // SAFETY: non-null pointers denote a live library object.
            unsafe { src.as_ref() }.map_or(0, |s| s.profiles().kind())
        }
        #[unsafe(no_mangle)]
        unsafe extern "C" fn $size(src: *const $source) -> usize {
            // SAFETY: non-null pointers denote a live library object.
            unsafe { src.as_ref() }
                .and_then(|s| s.profiles().icc)
                .map_or(0, |(_, b)| b.len())
        }
        #[unsafe(no_mangle)]
        unsafe extern "C" fn $raw(src: *const $source, out: *mut c_void) -> Error {
            guarded(|| {
                if out.is_null() {
                    return Err(NULL);
                }
                // SAFETY: non-null pointers denote a live library object.
                let s = unsafe { src.as_ref() }.ok_or(NULL)?;
                let (_, bytes) = s.profiles().icc.ok_or(NO_PROFILE)?;
                // SAFETY: C caller provides the queried size in writable storage.
                unsafe { ptr::copy(bytes.as_ptr(), out.cast(), bytes.len()) };
                Ok(())
            })
        }
        #[unsafe(no_mangle)]
        unsafe extern "C" fn $nclx(src: *const $source, out: *mut *mut Profile) -> Error {
            guarded(|| {
                if out.is_null() {
                    return Err(NULL);
                }
                // SAFETY: non-null pointers denote a live library object.
                let s = unsafe { src.as_ref() }.ok_or(NULL)?;
                let c = s.profiles().nclx.ok_or(NO_PROFILE)?;
                // SAFETY: Caller supplies a writable pointer slot. As in
                // libheif, clear it for invalid profiles but not absence.
                unsafe { out.write(ptr::null_mut()) };
                let profile = Box::new(nclx_profile(c)?);
                // SAFETY: This independently owned profile uses the same
                // allocator as the existing heif_nclx_color_profile_alloc.
                unsafe { out.write(Box::into_raw(profile)) };
                Ok(())
            })
        }
    };
}

profile_api!(
    Handle,
    heif_image_handle_get_color_profile_type,
    heif_image_handle_get_raw_color_profile_size,
    heif_image_handle_get_raw_color_profile,
    heif_image_handle_get_nclx_color_profile
);
profile_api!(
    Image,
    heif_image_get_color_profile_type,
    heif_image_get_raw_color_profile_size,
    heif_image_get_raw_color_profile,
    heif_image_get_nclx_color_profile
);

macro_rules! display_getters {
    ($source:ty,$field:ident,$ty:ty,$has:ident,$get:ident) => {
        #[unsafe(no_mangle)]
        unsafe extern "C" fn $has(src: *const $source) -> c_int {
            // SAFETY: non-null pointers denote a live library object.
            unsafe { src.as_ref() }
                .is_some_and(|s| s.profiles().display.$field.is_some())
                .into()
        }
        #[unsafe(no_mangle)]
        unsafe extern "C" fn $get(src: *const $source, out: *mut $ty) -> c_int {
            // SAFETY: non-null pointers denote a live library object.
            let Some(value) = unsafe { src.as_ref() }.and_then(|s| s.profiles().display.$field)
            else {
                return 0;
            };
            if !out.is_null() {
                // SAFETY: non-null out is writable for the indicated type.
                unsafe { out.write(value) };
            }
            1
        }
    };
}

display_getters!(
    Handle,
    clli,
    ContentLight,
    heif_image_handle_has_content_light_level,
    heif_image_handle_get_content_light_level
);
display_getters!(
    Handle,
    mdcv,
    Mastering,
    heif_image_handle_has_mastering_display_colour_volume,
    heif_image_handle_get_mastering_display_colour_volume
);
display_getters!(
    Handle,
    amve,
    Ambient,
    heif_image_handle_has_ambient_viewing_environment,
    heif_image_handle_get_ambient_viewing_environment
);
display_getters!(
    Image,
    amve,
    Ambient,
    heif_image_has_ambient_viewing_environment,
    heif_image_get_ambient_viewing_environment
);

// Unlike the handle getters these two image getters return void.
macro_rules! decoded_display {
    ($field:ident,$ty:ty,$has:ident,$get:ident) => {
        #[unsafe(no_mangle)]
        unsafe extern "C" fn $has(src: *const Image) -> c_int {
            // SAFETY: non-null pointers denote a live library object.
            unsafe { src.as_ref() }
                .is_some_and(|s| s.profiles.display.$field.is_some())
                .into()
        }
        #[unsafe(no_mangle)]
        unsafe extern "C" fn $get(src: *const Image, out: *mut $ty) {
            if !out.is_null() {
                // SAFETY: src is live for this call. out is writable for
                // the indicated type and disjoint from the library object.
                unsafe {
                    out.write(
                        src.as_ref()
                            .and_then(|s| s.profiles.display.$field)
                            .unwrap_or_default(),
                    )
                };
            }
        }
    };
}
decoded_display!(
    clli,
    ContentLight,
    heif_image_has_content_light_level,
    heif_image_get_content_light_level
);
decoded_display!(
    mdcv,
    Mastering,
    heif_image_has_mastering_display_colour_volume,
    heif_image_get_mastering_display_colour_volume
);

macro_rules! diffuse_white {
    ($source:ty,$has:ident,$get:ident) => {
        #[unsafe(no_mangle)]
        unsafe extern "C" fn $has(src: *const $source) -> c_int {
            // SAFETY: non-null pointers denote a live library object.
            unsafe { src.as_ref() }
                .is_some_and(|s| s.profiles().display.ndwt.is_some())
                .into()
        }
        #[unsafe(no_mangle)]
        unsafe extern "C" fn $get(src: *const $source) -> u32 {
            // SAFETY: non-null pointers denote a live library object.
            unsafe { src.as_ref() }
                .and_then(|s| s.profiles().display.ndwt)
                .unwrap_or(0)
        }
    };
}
diffuse_white!(
    Handle,
    heif_image_handle_has_nominal_diffuse_white_luminance,
    heif_image_handle_get_nominal_diffuse_white_luminance
);
diffuse_white!(
    Image,
    heif_image_has_nominal_diffuse_white_luminance,
    heif_image_get_nominal_diffuse_white_luminance
);

unsafe fn write_aspect(value: Option<(u32, u32)>, x: *mut u32, y: *mut u32) {
    let (h, v) = value.unwrap_or((1, 1));
    // SAFETY: caller supplies writable output words or null.
    unsafe {
        if !x.is_null() {
            x.write(h)
        }
        if !y.is_null() {
            y.write(v)
        }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_image_handle_get_pixel_aspect_ratio(
    src: *const Handle,
    x: *mut u32,
    y: *mut u32,
) -> c_int {
    // SAFETY: C passes a live handle and writable output words.
    let value = unsafe { src.as_ref() }.and_then(|s| s.profiles().display.pasp);
    // SAFETY: Both output words are writable or null per the C API.
    unsafe { write_aspect(value, x, y) };
    value.is_some().into()
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_image_get_pixel_aspect_ratio(
    src: *const Image,
    x: *mut u32,
    y: *mut u32,
) {
    // SAFETY: C passes a live image and writable output words.
    let value = unsafe { src.as_ref() }.and_then(|s| s.profiles.display.pasp);
    // SAFETY: Both output words are writable or null per the C API.
    unsafe { write_aspect(value, x, y) };
}

// Setters copy their arguments. A client may release the original data
// before adding planes or passing the image to an encoder.
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_image_set_raw_color_profile(
    image: Option<&mut Image>,
    kind: *const std::ffi::c_char,
    data: *const c_void,
    size: usize,
) -> Error {
    guarded(|| {
        let image = image.ok_or(NULL)?;
        if kind.is_null() || (size != 0 && data.is_null()) {
            return Err(NULL);
        }
        // SAFETY: profile type is a caller-owned NUL-terminated C string.
        let kind = unsafe { std::ffi::CStr::from_ptr(kind) };
        let fourcc = kind
            .to_bytes()
            .try_into()
            .map_err(|_| error(5, 0, c"Expected a four-character color profile type"))?;
        let mut copy = Vec::new();
        if size != 0 {
            copy.try_reserve_exact(size).map_err(|_| ALLOCATION)?;
            // SAFETY: the non-null source is readable for size bytes. The
            // successful reservation also checked the slice size bound.
            copy.extend_from_slice(unsafe { std::slice::from_raw_parts(data.cast(), size) });
        }
        image.profiles.icc = Some((u32::from_be_bytes(fourcc), copy));
        Ok(())
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_image_set_nclx_color_profile(
    image: Option<&mut Image>,
    profile: *const Profile,
) -> Error {
    guarded(|| {
        let image = image.ok_or(NULL)?;
        if profile.is_null() {
            return Err(NULL);
        }
        // SAFETY: only the four input fields are required. Decoded-only
        // chromaticity coordinates need not be initialized by the caller.
        let value = unsafe {
            Nclx {
                primaries: (*profile).color_primaries as u16,
                transfer: (*profile).transfer_characteristics as u16,
                matrix: (*profile).matrix_coefficients as u16,
                full_range: (*profile).full_range_flag != 0,
            }
        };
        image.profiles.nclx = (value != UNDEFINED).then_some(value);
        Ok(())
    })
}

#[unsafe(no_mangle)]
extern "C" fn heif_image_set_content_light_level(
    image: Option<&mut Image>,
    value: Option<&ContentLight>,
) {
    if let (Some(i), Some(v)) = (image, value) {
        i.profiles.display.clli =
            (v.max_content_light_level != 0 || v.max_pic_average_light_level != 0).then_some(*v);
    }
}

#[unsafe(no_mangle)]
extern "C" fn heif_image_set_mastering_display_colour_volume(
    image: Option<&mut Image>,
    value: Option<&Mastering>,
) {
    if let (Some(i), Some(v)) = (image, value) {
        i.profiles.display.mdcv = Some(*v);
    }
}

#[unsafe(no_mangle)]
extern "C" fn heif_image_set_ambient_viewing_environment(
    image: Option<&mut Image>,
    value: Option<&Ambient>,
) {
    if let (Some(i), Some(v)) = (image, value) {
        i.profiles.display.amve = Some(*v);
    }
}

#[unsafe(no_mangle)]
extern "C" fn heif_image_set_nominal_diffuse_white_luminance(
    image: Option<&mut Image>,
    value: u32,
) {
    if let Some(i) = image {
        i.profiles.display.ndwt = Some(value);
    }
}

#[unsafe(no_mangle)]
extern "C" fn heif_image_set_pixel_aspect_ratio(image: Option<&mut Image>, x: u32, y: u32) {
    if let Some(i) = image {
        i.profiles.display.pasp = Some((x, y));
    }
}
