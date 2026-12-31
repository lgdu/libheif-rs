// SPDX-License-Identifier: LGPL-3.0-or-later
//! Components are one-based. Packed RGB components share their plane and stride.
use super::{Handle, Image};
use crate::{Error, Failure, NULL, ffi::*, guarded};
use heif_core::ImageIndex;
use std::{
    collections::BTreeMap,
    ffi::{CString, c_char},
    ptr,
};
mod sensors;
pub(super) use sensors::{Pattern, Site};

#[derive(Default)]
pub(crate) struct Store {
    // cmpd types 0 (monochrome) and 1 (luma) share heif_channel_Y.
    // Preserve the original type when reading native uncompressed planes.
    pub(super) monochrome: bool,
    pub(super) extra: Vec<Extra>,
    pub(super) pattern: Option<Pattern>,
    pub(super) content: BTreeMap<u32, String>,
    sensor: sensors::Sensor,
}
pub(super) struct Extra {
    pub info: Info,
    pub id: u32,
    pub data: Vec<u128>,
    pub uri: Option<String>,
    pub _reservation: Option<crate::limits::Reservation>,
    pub stride: usize,
}
#[derive(Clone, Copy)]
pub(super) struct Info {
    pub channel: i32,
    pub width: u32,
    pub height: u32,
    pub kind: u16,
    pub format: i32,
    pub bits: i32,
}
pub(super) fn channel(kind: u16) -> i32 {
    match kind {
        0 => 0,
        1..=7 => i32::from(kind) - 1,
        8 => 12,
        9 => 13,
        11 => 11,
        _ => 65535,
    }
}
impl Image {
    pub(crate) fn unsigned_channel(&self, channel: i32) -> bool {
        !self
            .components
            .extra
            .iter()
            .any(|e| e.is_plane(channel) && e.info.format != 0)
    }
    fn native_count(&self) -> usize {
        self.channels
            .iter()
            .map(|c| match (c.plane.channel, self.chroma) {
                (10, 10 | 12 | 14) => 3,
                (10, 11 | 13 | 15) => 4,
                _ => 1,
            })
            .sum()
    }
    fn count(&self) -> usize {
        self.native_count() + self.components.extra.len()
    }
    // Locate a plane or an independently allocated custom component.
    pub(super) fn component(&self, id: u32) -> Option<(Info, usize, usize)> {
        // Extra components can precede planes added later. Their IDs must
        // stay fixed, including when a packed plane consumes 3 or 4 IDs.
        let extra = &self.components.extra;
        let before = extra.partition_point(|c| c.id < id);
        if let Some(c) = extra.get(before).filter(|c| c.id == id) {
            return Some((c.info, self.channels.len() + before, c.stride));
        }
        let mut n = (id.checked_sub(1)? as usize).checked_sub(before)?;
        for (i, c) in self.channels.iter().enumerate() {
            let p = &c.plane;
            let count = match (p.channel, self.chroma) {
                (10, 10 | 12 | 14) => 3,
                (10, 11 | 13 | 15) => 4,
                _ => 1,
            };
            if n < count {
                let kind = match p.channel {
                    0 if self.components.monochrome => 0,
                    0..=6 => (p.channel + 1) as u16,
                    10 => 4 + n as u16,
                    11 => 11,
                    12 => 8,
                    13 => 9,
                    _ => 65535,
                };
                return Some((
                    Info {
                        channel: p.channel,
                        width: p.width,
                        height: p.height,
                        kind,
                        format: 0,
                        bits: p.range,
                    },
                    i,
                    c.stride as usize,
                ));
            }
            n -= count;
        }
        None
    }
    pub(super) fn add_extra(&mut self, info: Info) -> Result<u32, Error> {
        let n = self.count();
        if n >= 256 {
            return Err(Failure::Limit.into());
        }
        if !(0..=128).contains(&info.bits) {
            return Err(BAD);
        }
        let unit = (info.bits as usize).div_ceil(8).next_power_of_two();
        let stride: usize = if info.bits == 0 {
            0
        } else {
            // Match the writable plane ABI without padding invisible rows.
            crate::limits::DISABLED
                .plane_layout(info.width, info.height, unit as u64)?
                .0
                .try_into()
                .map_err(|_| Failure::Limit)?
        };
        let len = stride
            .checked_mul(info.height as usize)
            .filter(|&v| v <= 256 << 20)
            .ok_or(Failure::Limit)?;
        let mut data = Vec::new();
        data.try_reserve_exact(len / 16)
            .map_err(|_| Failure::Memory)?;
        data.resize(len / 16, 0);
        self.components.extra.push(Extra {
            id: n as u32 + 1,
            info,
            uri: None,
            _reservation: None,
            data,
            stride,
        });
        Ok(n as u32 + 1)
    }
}
impl Extra {
    pub(super) fn is_plane(&self, channel: i32) -> bool {
        channel != 65535 && self.info.channel == channel && self.stride > 0 && !self.data.is_empty()
    }
    pub(super) fn bytes(&self) -> &[u8] {
        // SAFETY: the initialized vector is byte-addressable for its full length.
        unsafe { std::slice::from_raw_parts(self.data.as_ptr().cast(), self.data.len() * 16) }
    }
    pub(super) fn bytes_mut(&mut self) -> &mut [u8] {
        // SAFETY: every bit pattern is valid for u64 and we have exclusive access.
        unsafe {
            std::slice::from_raw_parts_mut(self.data.as_mut_ptr().cast(), self.data.len() * 16)
        }
    }
}
#[unsafe(no_mangle)]
extern "C" fn heif_image_add_component(
    img: Option<&mut Image>,
    w: i32,
    h: i32,
    kind: u16,
    format: i32,
    bits: i32,
    out: Option<&mut u32>,
) -> Error {
    guarded(|| {
        let img = img.ok_or(NULL)?;
        if w == 0 || h == 0 || !(1..=128).contains(&bits) {
            return Err(super::writable::BAD_PLANE);
        }
        if w < 0 || h < 0 {
            return Err(Failure::Limit.into());
        }
        put(
            out,
            img.add_extra(Info {
                width: w as u32,
                height: h as u32,
                kind,
                format,
                bits,
                channel: channel(kind),
            })?,
        );
        Ok(())
    })
}
#[unsafe(no_mangle)]
extern "C" fn heif_image_add_bayer_component(
    img: Option<&mut Image>,
    kind: u16,
    out: Option<&mut u32>,
) -> Error {
    guarded(|| {
        let out = out.ok_or(NULL)?;
        *out = img.ok_or(NULL)?.add_extra(Info {
            width: 0,
            height: 0,
            kind,
            format: 255,
            bits: 0,
            channel: channel(kind),
        })?;
        Ok(())
    })
}
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_image_set_gimi_component_content_id(
    img: Option<&mut Image>,
    id: u32,
    p: *const c_char,
) -> Error {
    guarded(|| {
        let img = img.ok_or(NULL)?;
        if p.is_null() {
            return Err(NULL);
        }
        img.component(id).ok_or(BAD)?;
        // SAFETY: the input ID is a terminated string.
        let id_text = unsafe { text(p) }
            .ok_or(NULL)?
            .into_string()
            .map_err(|_| BAD)?;
        img.components.content.insert(id, id_text);
        Ok(())
    })
}
get!(
    heif_image_get_number_of_used_components,
    Image,
    u32,
    0,
    |i| i.count() as u32
);
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_image_get_used_component_ids(img: Option<&Image>, ids: *mut u32) {
    if let Some(i) = img.filter(|_| !ids.is_null()) {
        for k in 0..i.count() {
            // SAFETY: caller provides count entries.
            unsafe { ids.add(k).write(k as u32 + 1) }
        }
    }
}
macro_rules! field {
    ($name:ident,$ty:ty,$fallback:expr,$field:ident) => {
        #[unsafe(no_mangle)]
        extern "C" fn $name(img: Option<&Image>, id: u32) -> $ty {
            img.and_then(|i| i.component(id))
                .map_or($fallback, |(d, _, _)| d.$field)
        }
    };
}
field!(heif_image_get_component_channel, i32, 0, channel);
field!(heif_image_get_component_width, u32, 0, width);
field!(heif_image_get_component_height, u32, 0, height);
#[unsafe(no_mangle)]
extern "C" fn heif_image_get_component_type(img: Option<&Image>, id: u32) -> u16 {
    img.map_or(0, |i| i.component(id).map_or(0x7fff, |(d, _, _)| d.kind))
}
field!(heif_image_get_component_datatype, i32, 255, format);
field!(heif_image_get_component_bits_per_pixel, i32, 0, bits);

macro_rules! typed {
    ($write:ident,$read:ident,$ty:ty) => {
        #[unsafe(no_mangle)]
        extern "C" fn $read(img: Option<&Image>, id: u32, row: Option<&mut usize>) -> *const $ty {
            let Some((img, (_, slot, stride))) = img.and_then(|i| Some((i, i.component(id)?)))
            else {
                put(row, 0);
                return ptr::null();
            };
            put(row, stride / size_of::<$ty>());
            if stride == 0 {
                return ptr::null();
            }
            if let Some(c) = img.channels.get(slot) {
                c.plane.pixels[c.offset..].as_ptr().cast()
            } else {
                img.components.extra[slot - img.channels.len()]
                    .data
                    .as_ptr()
                    .cast()
            }
        }
        #[unsafe(no_mangle)]
        extern "C" fn $write(
            img: Option<&mut Image>,
            id: u32,
            row: Option<&mut usize>,
        ) -> *mut $ty {
            let Some((img, (_, slot, stride))) = img.and_then(|i| {
                let c = i.component(id)?;
                Some((i, c))
            }) else {
                put(row, 0);
                return ptr::null_mut();
            };
            put(row, stride / size_of::<$ty>());
            if stride == 0 {
                return ptr::null_mut();
            }
            if let Some(c) = img.channels.get_mut(slot) {
                c.plane.pixels[c.offset..].as_mut_ptr().cast()
            } else {
                img.components.extra[slot - img.channels.len()]
                    .data
                    .as_mut_ptr()
                    .cast()
            }
        }
    };
}
typed!(
    heif_image_get_component,
    heif_image_get_component_readonly,
    u8
);
typed!(
    heif_image_get_component_uint16,
    heif_image_get_component_uint16_readonly,
    u16
);
typed!(
    heif_image_get_component_uint32,
    heif_image_get_component_uint32_readonly,
    u32
);
typed!(
    heif_image_get_component_uint64,
    heif_image_get_component_uint64_readonly,
    u64
);
typed!(
    heif_image_get_component_int8,
    heif_image_get_component_int8_readonly,
    i8
);
typed!(
    heif_image_get_component_int16,
    heif_image_get_component_int16_readonly,
    i16
);
typed!(
    heif_image_get_component_int32,
    heif_image_get_component_int32_readonly,
    i32
);
typed!(
    heif_image_get_component_int64,
    heif_image_get_component_int64_readonly,
    i64
);
typed!(
    heif_image_get_component_float32,
    heif_image_get_component_float32_readonly,
    f32
);
typed!(
    heif_image_get_component_float64,
    heif_image_get_component_float64_readonly,
    f64
);
typed!(
    heif_image_get_component_complex32,
    heif_image_get_component_complex32_readonly,
    [f32; 2]
);
typed!(
    heif_image_get_component_complex64,
    heif_image_get_component_complex64_readonly,
    [f64; 2]
);

#[derive(Clone, Copy)]
pub(crate) struct Field {
    kind: u16,
    bits: i32,
    format: i32,
}

// A handle describes the composed image, even when no pixels have been
// requested. The first dimg child defines the grid's native layout. Do
// not decode tiles or lose a separate Alpha plane on a derived item.
fn fields(h: &Handle) -> Option<Vec<Field>> {
    let i = ImageIndex::parse(h.bytes()).ok()?;
    let info = &h.info;
    let leaf = |mut id| {
        for _ in 0..32 {
            if !matches!(&i.item(id)?.kind, b"grid" | b"iden") {
                return Some(id);
            }
            id = i
                .references()
                .find(|r| r.from == id && &r.kind == b"dimg")?
                .to;
        }
        None
    };
    let id = leaf(info.id)?;
    let unsigned = |kind| Field {
        kind,
        bits: info.luma,
        format: 0,
    };
    // The reference populates iden before its child's display dimensions
    // are available. Its handle then has no inherited descriptions.
    let mut fields: Vec<_> = if &i.item(info.id)?.kind == b"iden" {
        Vec::new()
    } else if &i.item(id)?.kind == b"iovl" {
        (4..=6).map(unsigned).collect()
    } else if let Ok(comps) = i.component_descriptions(id) {
        comps
            .entries
            .iter()
            .map(|d| Field {
                kind: d.kind,
                bits: d.depth.into(),
                format: if d.depth == 0 { 255 } else { d.format as i32 },
            })
            .collect()
    } else if info.luma > 0 && !info.unci {
        if info.preferred.0 == 2 {
            vec![unsigned(0)]
        } else {
            (1..=3).map(unsigned).collect()
        }
    } else {
        return None;
    };
    // Child auxl is resolved only after a grid inherits the tile's
    // descriptors. Tile-only transparency is not a canvas component.
    if id != info.id && i.alpha_image_id(id).ok().flatten().is_some() {
        fields.retain(|f| f.kind != 7);
    }
    if let Some(aux) = i
        .alpha_image_id(info.id)
        .ok()
        .flatten()
        .filter(|_| !fields.iter().any(|f| f.kind == 7))
    {
        let alpha = leaf(aux)
            .and_then(|a| i.component_descriptions(a).ok())
            .and_then(|c| c.entries.first().map(|d| d.depth.into()))
            .unwrap_or(8);
        fields.push(Field {
            kind: 7,
            bits: alpha,
            format: 0,
        });
    }
    Some(fields)
}
fn descriptions(h: &Handle) -> &[Field] {
    h.component_cache
        .get_or_init(|| fields(h).unwrap_or_default())
}
get!(
    heif_image_handle_get_number_of_components,
    Handle,
    u32,
    0,
    |h| descriptions(h).len() as u32
);
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_image_handle_get_used_component_ids(h: Option<&Handle>, out: *mut u32) {
    if let Some(h) = h.filter(|_| !out.is_null()) {
        for pos in 0..descriptions(h).len() {
            // SAFETY: caller reserves one slot per component.
            unsafe { out.add(pos).write(pos as u32 + 1) }
        }
    }
}
fn desc(h: Option<&Handle>, id: u32) -> Option<Field> {
    descriptions(h?).get(id.checked_sub(1)? as usize).copied()
}
#[unsafe(no_mangle)]
extern "C" fn heif_image_handle_get_component_type(h: Option<&Handle>, id: u32) -> u16 {
    desc(h, id).map_or(0, |d| d.kind)
}
#[unsafe(no_mangle)]
extern "C" fn heif_image_handle_get_component_bits_per_pixel(h: Option<&Handle>, id: u32) -> i32 {
    desc(h, id).map_or(-1, |d| d.bits)
}
#[unsafe(no_mangle)]
extern "C" fn heif_image_handle_get_component_datatype(h: Option<&Handle>, id: u32) -> i32 {
    desc(h, id).map_or(255, |d| d.format)
}
fn cmpd(h: &Handle) -> Option<Vec<(u16, Option<CString>)>> {
    let props = crate::metadata::properties(h.bytes(), h.info.id);
    let Some(prop) = props.iter().find(|p| &p.kind == b"cmpd") else {
        // Short-form uncC synthesizes the component definition table from
        // its profile. An explicit table always takes precedence.
        let unc = props.iter().find(|p| &p.kind == b"uncC")?;
        let layout = heif_core::uncompressed::Layout::parse(None, unc.payload).ok()?;
        return Some(layout.components.iter().map(|c| (c.kind, None)).collect());
    };
    let data = prop.payload;
    let n = u32::from_be_bytes(data.get(..4)?.try_into().ok()?);
    if n > 65536 {
        return None;
    }
    let mut b = &data[4..];
    (0..n)
        .map(|_| {
            let kind = u16::from_be_bytes(b.get(..2)?.try_into().ok()?);
            b = &b[2..];
            let uri = if kind >= 0x8000 {
                let (v, r) = b.split_at_checked(b.iter().position(|&v| v == 0)? + 1)?;
                b = r;
                if v.len() > 1 {
                    Some(CString::from_vec_with_nul(v.to_vec()).ok()?)
                } else {
                    None
                }
            } else {
                None
            };
            Some((kind, uri))
        })
        .collect()
}
get!(
    heif_image_handle_get_number_of_cmpd_components,
    Handle,
    u32,
    0,
    |h| cmpd(h).map_or(0, |c| c.len() as u32)
);
#[unsafe(no_mangle)]
extern "C" fn heif_image_handle_get_cmpd_component_type(h: Option<&Handle>, idx: u32) -> u16 {
    h.and_then(cmpd)
        .and_then(|v| v.get(idx as usize).map(|e| e.0))
        .unwrap_or(0)
}
#[unsafe(no_mangle)]
extern "C" fn heif_image_handle_get_cmpd_component_type_uri(
    h: Option<&Handle>,
    idx: u32,
) -> *const c_char {
    h.and_then(cmpd)
        .and_then(|v| {
            v.get(idx as usize)
                .map(|e| crate::metadata::copy_string(e.1.as_ref()))
        })
        .unwrap_or(ptr::null())
}
