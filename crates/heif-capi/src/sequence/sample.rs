// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;

#[derive(Clone, Default)]
pub(crate) struct ImageExtra {
    pub(crate) duration: u32,
    pub(crate) content: Option<CString>,
    pub(crate) tai: Option<Timestamp>,
    pub(crate) projection: Option<i32>,
}
impl ImageExtra {
    pub(super) fn from_sample(duration: u32, m: Option<&SampleMetadata>) -> Self {
        Self {
            duration,
            content: m
                .and_then(|s| s.content_id.as_deref())
                .and_then(|s| CString::new(s).ok()),
            tai: m.and_then(|s| s.timestamp).map(|v| Timestamp {
                version: 1,
                tai_timestamp: v.tai_timestamp,
                synchronization_state: v.synchronization_state.into(),
                timestamp_generation_failure: v.timestamp_generation_failure.into(),
                timestamp_is_modified: v.timestamp_is_modified.into(),
            }),
            ..Default::default()
        }
    }
    pub(super) fn metadata(&self, opts: &TrackOptions) -> Result<SampleMetadata, Error> {
        let content_id = self
            .content
            .as_ref()
            .filter(|s| opts.gimi != 0 && !s.is_empty())
            .map(|s| s.to_string_lossy().into_owned());
        let timestamp =
            self.tai
                .filter(|_| opts.timestamps != 0)
                .map(|v| heif_core::TaiTimestamp {
                    tai_timestamp: v.tai_timestamp,
                    synchronization_state: v.synchronization_state != 0,
                    timestamp_generation_failure: v.timestamp_generation_failure != 0,
                    timestamp_is_modified: v.timestamp_is_modified != 0,
                });
        if (opts.timestamps == 2 && timestamp.is_none()) || (opts.gimi == 2 && content_id.is_none())
        {
            return Err(error(9, 0, c"Missing mandatory sample metadata"));
        }
        Ok(SampleMetadata {
            content_id,
            timestamp,
        })
    }
}

#[derive(Default)]
pub(super) struct Sample {
    pub bytes: Vec<u8>,
    pub extra: ImageExtra,
}
alloc!(heif_raw_sequence_sample_alloc, Sample);
release!(heif_raw_sequence_sample_release, Sample);
get!(
    heif_raw_sequence_sample_get_data_size,
    Sample,
    usize,
    0,
    |s| s.bytes.len()
);
get!(heif_raw_sequence_sample_get_duration, Sample, u32, 0, |s| s
    .extra
    .duration);
set!(
    heif_raw_sequence_sample_set_duration,
    Sample,
    u32,
    |s, v| s.extra.duration = v
);
get!(heif_image_get_duration, Image, u32, 0, |s| s.extra.duration);
set!(heif_image_set_duration, Image, u32, |s, v| s
    .extra
    .duration =
    v);
get!(
    heif_raw_sequence_sample_get_gimi_sample_content_id,
    Sample,
    *const c_char,
    ptr::null(),
    |s| crate::metadata::copy_string(Some(
        s.extra.content.as_ref().unwrap_or(&CString::default())
    ))
);
get!(
    heif_image_get_gimi_sample_content_id,
    Image,
    *const c_char,
    ptr::null(),
    |s| crate::metadata::copy_string(s.extra.content.as_ref().filter(|id| !id.is_empty()))
);
get!(
    heif_raw_sequence_sample_get_tai_timestamp,
    Sample,
    *const Timestamp,
    ptr::null(),
    |s| s.extra.tai.as_ref().map_or(ptr::null(), ptr::from_ref)
);
get!(
    heif_raw_sequence_sample_has_tai_timestamp,
    Sample,
    i32,
    0,
    |s| s.extra.tai.is_some().into()
);
// The destination packet is always initialized at the supported version.
// Only copy fields present in the source and destination.
fn timestamp_v1(v: &Timestamp) -> Timestamp {
    if v.version == 0 {
        Timestamp::default()
    } else {
        Timestamp { version: 1, ..*v }
    }
}
set!(
    heif_raw_sequence_sample_set_tai_timestamp,
    Sample,
    Option<&Timestamp>,
    |s, v| s.extra.tai = v.map(timestamp_v1)
);
get!(heif_image_get_omaf_image_projection, Image, i32, 0, |s| s
    .extra
    .projection
    .unwrap_or(255));
set!(heif_image_set_omaf_image_projection, Image, i32, |s, v| s
    .extra
    .projection =
    Some(v));
#[unsafe(no_mangle)]
extern "C" fn heif_image_get_tai_timestamp(
    s: Option<&Image>,
    out: Option<&mut *mut Timestamp>,
) -> Error {
    guarded(|| {
        *out.ok_or(NULL)? = s.ok_or(NULL)?.extra.tai.map_or(ptr::null_mut(), owned);
        Ok(())
    })
}
#[unsafe(no_mangle)]
extern "C" fn heif_image_set_tai_timestamp(s: Option<&mut Image>, v: Option<&Timestamp>) -> Error {
    guarded(|| {
        s.ok_or(NULL)?.extra.tai = v.map(timestamp_v1);
        Ok(())
    })
}
#[unsafe(no_mangle)]
extern "C" fn heif_raw_sequence_sample_get_data(
    s: Option<&Sample>,
    n: Option<&mut usize>,
) -> *const u8 {
    let b = s.map_or(&[][..], |s| s.bytes.as_slice());
    put(n, b.len());
    if b.is_empty() {
        ptr::null()
    } else {
        b.as_ptr()
    }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_raw_sequence_sample_set_data(
    s: Option<&mut Sample>,
    p: *const u8,
    n: usize,
) -> Error {
    guarded(|| {
        // SAFETY: caller supplies n readable bytes. Copy before replacing the old data.
        s.ok_or(NULL)?.bytes = unsafe { array(p, n)? };
        Ok(())
    })
}
macro_rules! content {
    ($name:ident,$ty:ty,$($field:ident).+) => {
        #[unsafe(no_mangle)]
        unsafe extern "C" fn $name(s:Option<&mut $ty>,value:*const c_char){
            if let Some(s)=s{
                // SAFETY: the input string is null or terminated for this call.
                s.$($field).+ =unsafe{text(value)};
            }
        }
    }
}
content!(heif_image_set_gimi_sample_content_id, Image, extra.content);
content!(
    heif_raw_sequence_sample_set_gimi_sample_content_id,
    Sample,
    extra.content
);
content!(heif_track_options_set_gimi_track_id, TrackOptions, content);
#[derive(Clone)]
pub(super) struct TrackOptions {
    pub scale: u32,
    pub content: Option<CString>,
    pub interleaved: bool,
    pub timestamps: i32,
    pub clock: Option<ClockInfo>,
    pub gimi: i32,
}
impl Default for TrackOptions {
    fn default() -> Self {
        Self {
            scale: 90000,
            content: None,
            interleaved: false,
            timestamps: 0,
            clock: None,
            gimi: 0,
        }
    }
}
alloc!(heif_track_options_alloc, TrackOptions);
release!(heif_track_options_release, TrackOptions);
set!(
    heif_track_options_set_timescale,
    TrackOptions,
    u32,
    |o, v| o.scale = v
);
set!(
    heif_track_options_set_interleaved_sample_aux_infos,
    TrackOptions,
    i32,
    |o, v| o.interleaved = v != 0
);
set!(
    heif_track_options_enable_sample_gimi_content_ids,
    TrackOptions,
    i32,
    |o, v| o.gimi = v
);
#[unsafe(no_mangle)]
extern "C" fn heif_track_options_enable_sample_tai_timestamps(
    o: Option<&mut TrackOptions>,
    c: Option<&ClockInfo>,
    v: i32,
) -> Error {
    guarded(|| {
        let o = o.ok_or(NULL)?;
        if c.is_none() && v != 0 {
            return Err(error(5, 0, c"Missing TAI clock"));
        }
        if !(0..=2).contains(&v) {
            return Err(BAD);
        }
        o.clock = c.map(|v| {
            if v.version == 0 {
                ClockInfo::default()
            } else {
                ClockInfo { version: 1, ..*v }
            }
        });
        o.timestamps = v;
        Ok(())
    })
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct SequenceOptions {
    pub version: u8,
    pub profile: *const crate::options::Profile,
    pub conversion: crate::options::Color,
    pub gop: i32,
    pub min: i32,
    pub max: i32,
    pub alpha: i32,
    pub intent: i32,
}
impl Default for SequenceOptions {
    fn default() -> Self {
        Self {
            version: 3,
            profile: ptr::null(),
            conversion: crate::options::COLOR,
            gop: 1,
            min: 0,
            max: 0,
            alpha: 1,
            intent: 0,
        }
    }
}
alloc!(heif_sequence_encoding_options_alloc, SequenceOptions);
release!(heif_sequence_encoding_options_release, SequenceOptions);
#[unsafe(no_mangle)]
pub(super) unsafe extern "C" fn heif_sequence_encoding_options_copy(
    dst: *mut SequenceOptions,
    src: *const SequenceOptions,
) {
    if src.is_null() || dst.is_null() {
        return;
    }
    // SAFETY: only the common version of both C structures is addressable.
    unsafe {
        let n = (*src).version.min((*dst).version);
        // The upstream switch has no default for two unknown versions.
        if !(1..=3).contains(&n) {
            return;
        }
        (*dst).profile = (*src).profile;
        (*dst).conversion = (*src).conversion;
        if n >= 2 {
            (*dst).gop = (*src).gop;
            (*dst).min = (*src).min;
            (*dst).max = (*src).max;
            (*dst).alpha = (*src).alpha;
        }
        if n >= 3 {
            (*dst).intent = (*src).intent;
        }
    }
}

#[cfg(all(
    test,
    target_pointer_width = "64",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
#[test]
fn c_layout() {
    crate::layout::fields!("heif_sequence_encoding_options", SequenceOptions, version=>version,
        output_nclx_profile=>profile, color_conversion_options=>conversion, gop_structure=>gop,
        keyframe_distance_min=>min, keyframe_distance_max=>max, save_alpha_channel=>alpha, content_kind=>intent);
}
