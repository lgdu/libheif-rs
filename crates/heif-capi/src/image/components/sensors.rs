// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;
mod display;
mod portable;
#[cfg(test)]
mod upstream;

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct Site {
    pub id: u32,
    pub gain: f32,
}
#[derive(Clone)]
pub(crate) struct Pattern {
    pub w: u16,
    pub h: u16,
    pub sites: Vec<Site>,
}
#[derive(Clone)]
struct Polar {
    ids: Vec<u32>,
    w: u16,
    h: u16,
    angles: Vec<f32>,
}
#[derive(Clone)]
struct Bad {
    ids: Vec<u32>,
    applied: i32,
    rows: Vec<u32>,
    cols: Vec<u32>,
    pixels: Vec<[u32; 2]>,
}
#[derive(Clone)]
struct Nuc {
    ids: Vec<u32>,
    applied: i32,
    w: u32,
    h: u32,
    gains: Vec<f32>,
    offsets: Vec<f32>,
}
#[derive(Clone, Default)]
pub(super) struct Sensor {
    incompatible: bool,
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

// The C API uses one-based component IDs. On disk these tables refer to
// zero-based cmpd definitions. uncC can reference a definition more than once.
use heif_core::uncompressed::{
    self as unc,
    boxes::{Property, UncompressedBox},
};

impl Image {
    pub(in crate::image) fn sensor_properties(
        &self,
        template: &unc::Image,
    ) -> Result<Vec<Property>, Error> {
        let tables = &self.components.sensor;
        if tables.polar.is_empty() && tables.bad.is_empty() && tables.nuc.is_empty() {
            return Ok(Vec::new());
        }
        // Layout::write_properties puts data planes first, then Bayer reference
        // kinds in first-use order. A reference can precede a plane in the API.
        let mut map = BTreeMap::new();
        for id in 1..=self.count() as u32 {
            if self.component(id).is_some_and(|(_, _, stride)| stride != 0) {
                map.insert(id, map.len() as u32);
            }
        }
        if let Some(pat) = &self.components.pattern {
            let desc = template.component_descriptions().map_err(Failure::from)?;
            for (site, ref_id) in pat.sites.iter().zip(desc.site_ids) {
                map.insert(site.id, ref_id - 1);
            }
        }
        self.sensor_boxes(&map)
    }

    fn sensor_boxes(&self, map: &BTreeMap<u32, u32>) -> Result<Vec<Property>, Error> {
        let tables = &self.components.sensor;
        let ids = |src: &[u32]| -> Result<Vec<u32>, Error> {
            let mut indices = src
                .iter()
                .map(|id| map.get(id).copied().ok_or(BAD))
                .collect::<Result<Vec<_>, _>>()?;
            indices.sort_unstable();
            indices.dedup();
            Ok(indices)
        };
        let bits = |src: &[f32]| src.iter().map(|v| v.to_bits()).collect();
        let mut out = Vec::new();
        for p in &tables.polar {
            out.push(Property::Polarization {
                ids: ids(&p.ids)?,
                width: p.w,
                height: p.h,
                angles: bits(&p.angles),
            });
        }
        for p in &tables.bad {
            out.push(Property::BadPixels {
                ids: ids(&p.ids)?,
                applied: p.applied != 0,
                rows: p.rows.clone(),
                columns: p.cols.clone(),
                pixels: p.pixels.clone(),
            });
        }
        for p in &tables.nuc {
            out.push(Property::NonUniformity {
                ids: ids(&p.ids)?,
                applied: p.applied != 0,
                width: p.w,
                height: p.h,
                gains: bits(&p.gains),
                offsets: bits(&p.offsets),
            });
        }
        Ok(out)
    }

    pub(in crate::image) fn read_sensors(
        &mut self,
        props: &[heif_core::BoxView<'_>],
    ) -> Result<(), Error> {
        self.read_sensor_tables(props, false)
    }

    fn read_sensor_tables(
        &mut self,
        props: &[heif_core::BoxView<'_>],
        compressed: bool,
    ) -> Result<(), Error> {
        let mut sensors = props
            .iter()
            .filter(|p| matches!(&p.kind, b"splz" | b"sbpm" | b"snuc"))
            .peekable();
        if sensors.peek().is_none() {
            return Ok(());
        }
        let parse = |p| {
            UncompressedBox::from_property(p).map_err(|e| match e {
                unc::boxes::BoxError::Item(e) => Failure::from(e),
                _ => Failure::UnsupportedFeature,
            })
        };
        // Packed RGB from unci can replace the source component order or
        // even the color model. Bind it by type, like a compressed image.
        let by_kind = compressed || (self.colorspace == 1 && matches!(self.chroma, 10 | 11));
        let mut map: Vec<Vec<u32>> = Vec::new();
        let mut definitions = Vec::new();
        if let Some(p) = props.iter().find(|p| &p.kind == b"cmpd") {
            if let Property::Definitions(v) = parse(*p)? {
                if by_kind && (v.is_empty() || v.len() > self.count()) {
                    self.components.sensor = Sensor::stale();
                    return Ok(());
                }
                map.resize_with(v.len(), Vec::new);
                if by_kind && self.bind_sensor_channels(&v, &mut map).is_err() {
                    self.components.sensor = Sensor::stale();
                    return Ok(());
                }
                definitions = v;
            }
        }
        let mut bind = |index: usize, id: u32| -> Result<(), Error> {
            let group = map.get_mut(index).ok_or(Failure::Invalid)?;
            // Plane IDs arrive in increasing order. Repeated Bayer sites
            // for one definition all refer to the same reference ID.
            if group.last() != Some(&id) {
                group.push(id);
            }
            Ok(())
        };
        if let Some(p) = props.iter().find(|p| !by_kind && &p.kind == b"uncC") {
            if let Property::Configuration(c) = parse(*p)? {
                for (id, channel) in (1..).zip(&c.components) {
                    bind(channel.index as usize, id)?;
                }
            }
        }
        if let Some(pat) = &self.components.pattern {
            let p = props
                .iter()
                .find(|p| &p.kind == b"cpat")
                .ok_or(Failure::Invalid)?;
            // A transformed Bayer pattern can start at a different site and
            // enumerate its reference IDs in a new order. Bind by kind.
            let mut ids = BTreeMap::new();
            for site in &pat.sites {
                ids.insert(self.component(site.id).ok_or(BAD)?.0.kind, site.id);
            }
            for record in p
                .payload
                .get(8..)
                .ok_or(Failure::Truncated)?
                .chunks_exact(8)
            {
                let index =
                    u32::from_be_bytes(record[..4].try_into().map_err(|_| Failure::Truncated)?);
                let kind = definitions.get(index as usize).ok_or(BAD)?.kind;
                bind(index as usize, *ids.get(&kind).ok_or(BAD)?)?;
            }
        }
        // Empty lists mean all *source* components. If the output adds a
        // plane (notably opaque alpha), bind this wildcard to the original
        // IDs. Keep the compact form when the set of channels is unchanged.
        let narrow_all = by_kind && map.len() < self.count();
        let ids = |mut indices: Vec<u32>| -> Result<Vec<u32>, Error> {
            if narrow_all && indices.is_empty() {
                indices.extend(0..map.len() as u32);
            }
            // Never expand a repeated index into the same group twice.
            indices.sort_unstable();
            indices.dedup();
            let mut ids = Vec::new();
            for i in indices {
                ids.extend_from_slice(map.get(i as usize).ok_or(Failure::Invalid)?);
            }
            ids.sort_unstable();
            ids.dedup();
            Ok(ids)
        };
        let floats = |values: Vec<u32>| values.into_iter().map(f32::from_bits).collect();
        let sensor = &mut self.components.sensor;
        for &p in sensors {
            match parse(p)? {
                Property::Polarization {
                    ids: idx,
                    width: w,
                    height: h,
                    angles,
                } => sensor.polar.push(Polar {
                    ids: ids(idx)?,
                    w,
                    h,
                    angles: floats(angles),
                }),
                Property::BadPixels {
                    ids: idx,
                    applied,
                    rows,
                    columns: cols,
                    pixels,
                } => sensor.bad.push(Bad {
                    ids: ids(idx)?,
                    applied: applied.into(),
                    rows,
                    cols,
                    pixels,
                }),
                Property::NonUniformity {
                    ids: idx,
                    applied,
                    width: w,
                    height: h,
                    gains,
                    offsets,
                } => sensor.nuc.push(Nuc {
                    ids: ids(idx)?,
                    applied: applied.into(),
                    w,
                    h,
                    gains: floats(gains),
                    offsets: floats(offsets),
                }),
                _ => return Err(Failure::Invalid.into()),
            }
        }
        Ok(())
    }
}

#[cfg(all(
    test,
    target_pointer_width = "64",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
#[test]
fn c_layout() {
    crate::layout::fields!("heif_bayer_pattern_pixel", Site, component_id=>id, component_gain=>gain);
}
