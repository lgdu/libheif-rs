// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct Site {
    pub id: u32,
    pub gain: f32,
}
pub(crate) struct Pattern {
    pub w: u16,
    pub h: u16,
    pub sites: Vec<Site>,
}
struct Polar {
    ids: Vec<u32>,
    w: u16,
    h: u16,
    angles: Vec<f32>,
}
struct Bad {
    ids: Vec<u32>,
    applied: i32,
    rows: Vec<u32>,
    cols: Vec<u32>,
    pixels: Vec<[u32; 2]>,
}
struct Nuc {
    ids: Vec<u32>,
    applied: i32,
    w: u32,
    h: u32,
    gains: Vec<f32>,
    offsets: Vec<f32>,
}
#[derive(Default)]
pub(super) struct Sensor {
    polar: Vec<Polar>,
    bad: Vec<Bad>,
    nuc: Vec<Nuc>,
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_image_set_bayer_pattern(
    img: Option<&mut Image>,
    _id: u32,
    w: u16,
    h: u16,
    p: *const Site,
) -> Error {
    guarded(|| {
        if p.is_null() {
            return Err(NULL);
        }
        let i = img.ok_or(NULL)?;
        if w == 0 || h == 0 {
            return Err(BAD);
        }
        // SAFETY: the pattern contains w*h consecutive C records.
        let sites = unsafe { array(p, w as usize * h as usize)? };
        // libheif 1.23.7 has one pattern per image, independent of the lookup ID.
        i.components.pattern = Some(Pattern { w, h, sites });
        Ok(())
    })
}
#[unsafe(no_mangle)]
extern "C" fn heif_image_get_bayer_pattern_size(
    i: Option<&Image>,
    _id: u32,
    w: Option<&mut u16>,
    h: Option<&mut u16>,
) -> i32 {
    let p = i.and_then(|i| i.components.pattern.as_ref());
    put(w, p.map_or(0, |v| v.w));
    put(h, p.map_or(0, |v| v.h));
    p.is_some().into()
}
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_image_get_bayer_pattern(
    i: Option<&Image>,
    _id: u32,
    out: *mut Site,
) -> Error {
    guarded(|| {
        if out.is_null() {
            return Err(NULL);
        }
        let v = i.ok_or(NULL)?.components.pattern.as_ref().ok_or(BAD)?;
        // SAFETY: caller has queried the pattern size.
        unsafe {
            list(out, v.sites.len(), &v.sites);
        }
        Ok(())
    })
}
#[unsafe(no_mangle)]
extern "C" fn heif_polarization_angle_no_filter() -> f32 {
    f32::from_bits(u32::MAX)
}
#[unsafe(no_mangle)]
extern "C" fn heif_polarization_angle_is_no_filter(angle: f32) -> i32 {
    (angle.to_bits() == u32::MAX).into()
}
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_image_add_polarization_pattern(
    i: Option<&mut Image>,
    n: u32,
    ids: *const u32,
    w: u16,
    h: u16,
    p: *const f32,
) -> Error {
    guarded(|| {
        if p.is_null() || (n > 0 && ids.is_null()) {
            return Err(NULL);
        }
        let i = i.ok_or(NULL)?;
        if w == 0 || h == 0 {
            return Err(BAD);
        }
        // SAFETY: the caller provides n component indices and w*h angles.
        let v = unsafe {
            Polar {
                ids: array(ids, n as usize)?,
                w,
                h,
                angles: array(p, w as usize * h as usize)?,
            }
        };
        i.components.sensor.polar.push(v);
        Ok(())
    })
}
get!(
    heif_image_get_number_of_polarization_patterns,
    Image,
    i32,
    0,
    |i| i.components.sensor.polar.len() as i32
);
get!(
    heif_image_get_number_of_sensor_bad_pixels_maps,
    Image,
    i32,
    0,
    |i| i.components.sensor.bad.len() as i32
);
get!(
    heif_image_get_number_of_sensor_nucs,
    Image,
    i32,
    0,
    |i| i.components.sensor.nuc.len() as i32
);
#[unsafe(no_mangle)]
extern "C" fn heif_image_get_polarization_pattern_index_for_component(
    i: Option<&Image>,
    id: u32,
) -> i32 {
    i.and_then(|i| {
        i.components
            .sensor
            .polar
            .iter()
            .position(|p| p.ids.is_empty() || p.ids.contains(&id))
    })
    .map_or(-1, |k| k as i32)
}
#[unsafe(no_mangle)]
extern "C" fn heif_image_get_polarization_pattern_info(
    i: Option<&Image>,
    k: i32,
    n: Option<&mut u32>,
    w: Option<&mut u16>,
    h: Option<&mut u16>,
) -> Error {
    guarded(|| {
        let p = i
            .ok_or(NULL)?
            .components
            .sensor
            .polar
            .get(k as usize)
            .ok_or(BAD)?;
        put(n, p.ids.len() as u32);
        put(w, p.w);
        put(h, p.h);
        Ok(())
    })
}
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_image_add_sensor_bad_pixels_map(
    i: Option<&mut Image>,
    n: u32,
    ids: *const u32,
    applied: i32,
    nr: u32,
    r: *const u32,
    nc: u32,
    c: *const u32,
    np: u32,
    p: *const [u32; 2],
) -> Error {
    guarded(|| {
        if (n > 0 && ids.is_null())
            || (nr > 0 && r.is_null())
            || (nc > 0 && c.is_null())
            || (np > 0 && p.is_null())
        {
            return Err(NULL);
        }
        let i = i.ok_or(NULL)?;
        // SAFETY: each independent pointer is paired with the preceding count.
        let v = unsafe {
            Bad {
                ids: array(ids, n as usize)?,
                applied: (applied != 0).into(),
                rows: array(r, nr as usize)?,
                cols: array(c, nc as usize)?,
                pixels: array(p, np as usize)?,
            }
        };
        i.components.sensor.bad.push(v);
        Ok(())
    })
}
#[unsafe(no_mangle)]
extern "C" fn heif_image_get_sensor_bad_pixels_map_info(
    i: Option<&Image>,
    k: i32,
    n: Option<&mut u32>,
    a: Option<&mut i32>,
    r: Option<&mut u32>,
    c: Option<&mut u32>,
    m: Option<&mut u32>,
) -> Error {
    guarded(|| {
        let p = i
            .ok_or(NULL)?
            .components
            .sensor
            .bad
            .get(k as usize)
            .ok_or(BAD)?;
        put(n, p.ids.len() as u32);
        put(a, p.applied);
        put(r, p.rows.len() as u32);
        put(c, p.cols.len() as u32);
        put(m, p.pixels.len() as u32);
        Ok(())
    })
}
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_image_add_sensor_nuc(
    i: Option<&mut Image>,
    n: u32,
    ids: *const u32,
    applied: i32,
    w: u32,
    h: u32,
    g: *const f32,
    o: *const f32,
) -> Error {
    guarded(|| {
        if g.is_null() || o.is_null() || (n > 0 && ids.is_null()) {
            return Err(NULL);
        }
        let i = i.ok_or(NULL)?;
        if w == 0 || h == 0 {
            return Err(BAD);
        }
        let size = (w as usize).checked_mul(h as usize).ok_or(BAD)?;
        // SAFETY: both data arrays are w*h floats and the component list has n entries.
        let v = unsafe {
            Nuc {
                ids: array(ids, n as usize)?,
                applied: (applied != 0).into(),
                w,
                h,
                gains: array(g, size)?,
                offsets: array(o, size)?,
            }
        };
        i.components.sensor.nuc.push(v);
        Ok(())
    })
}
#[unsafe(no_mangle)]
extern "C" fn heif_image_get_sensor_nuc_info(
    i: Option<&Image>,
    k: i32,
    n: Option<&mut u32>,
    a: Option<&mut i32>,
    w: Option<&mut u32>,
    h: Option<&mut u32>,
) -> Error {
    guarded(|| {
        let p = i
            .ok_or(NULL)?
            .components
            .sensor
            .nuc
            .get(k as usize)
            .ok_or(BAD)?;
        put(n, p.ids.len() as u32);
        put(a, p.applied);
        put(w, p.w);
        put(h, p.h);
        Ok(())
    })
}
macro_rules! data{
    ($name:ident,$group:ident,[$($required:ident),*],$($field:ident:$ty:ty),+)=>{
        #[unsafe(no_mangle)]
        unsafe extern "C" fn $name(i:Option<&Image>,k:i32,$($field:*mut $ty),+)->Error{
            guarded(||{
                $(if $required.is_null() {return Err(NULL);})*
                let v=i.ok_or(NULL)?.components.sensor.$group.get(k as usize).ok_or(BAD)?;
                // SAFETY: each optional destination has the capacity returned by its info query.
                unsafe{$(list($field,v.$field.len(),&v.$field);)+}
                Ok(())
            })
        }
    }
}
data!(heif_image_get_polarization_pattern_data,polar,[angles],ids:u32,angles:f32);
data!(heif_image_get_sensor_bad_pixels_map_data,bad,[],ids:u32,rows:u32,cols:u32,pixels:[u32;2]);
data!(heif_image_get_sensor_nuc_data,nuc,[],ids:u32,gains:f32,offsets:f32);

#[cfg(all(
    test,
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
#[test]
fn c_layout() {
    crate::layout::fields!("heif_bayer_pattern_pixel", Site, component_id=>id, component_gain=>gain);
}
