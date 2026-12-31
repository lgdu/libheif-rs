// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;
use heif_core::{MaskImage, Region, RegionTransform};

struct Item {
    id: u32,
    data: Arc<[u8]>,
    cell: Shared<RegionItem>,
}
struct Shape {
    size: (u32, u32),
    data: Arc<[u8]>,
    region: Region,
}
impl Shape {
    fn transform(&self, id: u32) -> Result<RegionTransform, Error> {
        ImageIndex::parse(&self.data)
            .and_then(|i| i.libheif_region_transform(id, self.size))
            .map_err(|e| Failure::from(e).into())
    }
}
release!(heif_region_item_release, Item);
release!(heif_region_release, Shape);
get!(heif_region_item_get_id, Item, u32, 0, |r| r.id);
get!(
    heif_region_item_get_number_of_regions,
    Item,
    i32,
    0,
    |r| lock(&r.cell).regions.len() as i32
);
get!(heif_region_get_type, Shape, i32, -1, |s| match s.region {
    Region::Point(_) => 0,
    Region::Rectangle { .. } => 1,
    Region::Ellipse { .. } => 2,
    Region::Polygon(_) => 3,
    Region::ReferencedMask { .. } => 4,
    Region::InlineMask { .. } => 5,
    Region::Polyline(_) => 6,
});
#[unsafe(no_mangle)]
extern "C" fn heif_context_get_region_item(
    c: Option<&Context>,
    id: u32,
    out: Option<&mut *mut Item>,
) -> Error {
    guarded(|| {
        let c = c.ok_or(NULL)?;
        let out = out.ok_or(NULL)?;
        let cell = if let Some(a) = c.settings.notes().added.get(&id) {
            let Kind::Region(r) = &a.kind else {
                return Err(Failure::NoItem.into());
            };
            r.clone()
        } else {
            if c.bytes().is_empty() {
                return Err(Failure::NoItem.into());
            }
            let index = crate::decode::parse_index(c.bytes())?;
            if !index.item(id).is_some_and(|item| &item.kind == b"rgan") {
                return Err(Failure::NoItem.into());
            }
            Arc::new(Mutex::new(
                index.region_item_for_libheif(id).map_err(Failure::from)?,
            ))
        };
        *out = owned(Item {
            id,
            cell,
            data: Arc::from(c.bytes()),
        });
        Ok(())
    })
}
#[unsafe(no_mangle)]
extern "C" fn heif_image_handle_add_region_item(
    h: Option<&Handle>,
    w: u32,
    b: u32,
    out: Option<&mut *mut Item>,
) -> Error {
    guarded(|| {
        let h = h.ok_or(NULL)?;
        if w == 0 || b == 0 {
            return Err(BAD);
        }
        let cell = Arc::new(Mutex::new(RegionItem {
            reference_size: (w, b),
            regions: vec![],
        }));
        let id = h.settings().notes().add(h, Kind::Region(cell.clone()))?;
        if let Some(out) = out {
            *out = owned(Item {
                id,
                cell,
                data: Arc::from(h.bytes()),
            });
        }
        Ok(())
    })
}
#[unsafe(no_mangle)]
extern "C" fn heif_region_item_get_reference_size(
    item: Option<&Item>,
    w: Option<&mut u32>,
    h: Option<&mut u32>,
) {
    if let Some(i) = item {
        let (a, b) = lock(&i.cell).reference_size;
        put(w, a);
        put(h, b)
    }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_region_item_get_list_of_regions(
    item: Option<&Item>,
    out: *mut *mut Shape,
    n: i32,
) -> i32 {
    let Some(i) = item else { return 0 };
    let r = lock(&i.cell);
    if out.is_null() {
        return r.regions.len() as i32;
    }
    let n = r.regions.len().min(n.max(0) as usize);
    for (j, v) in r.regions.iter().take(n).enumerate() {
        let p = owned(Shape {
            region: v.clone(),
            data: i.data.clone(),
            size: r.reference_size,
        });
        // SAFETY: caller supplies n output slots.
        unsafe { out.add(j).write(p) }
    }
    n as i32
}
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_region_release_many(items: *const *mut Shape, n: i32) {
    if !items.is_null() {
        for i in 0..n {
            // SAFETY: caller transfers n distinct shape handles, not the containing array.
            unsafe { heif_region_release(*items.add(i as usize)) }
        }
    }
}
type Out<'a> = Option<&'a mut *mut Shape>;
fn add(i: Option<&Item>, region: Region, out: Out<'_>) -> Result<(), Error> {
    let i = i.ok_or(NULL)?;
    let mut r = lock(&i.cell);
    if r.regions.len() >= 255 {
        return Err(Failure::Limit.into());
    }
    if let Some(o) = out {
        *o = owned(Shape {
            size: r.reference_size,
            data: i.data.clone(),
            region: region.clone(),
        })
    }
    r.regions.push(region);
    Ok(())
}
#[unsafe(no_mangle)]
extern "C" fn heif_region_item_add_region_point(
    i: Option<&Item>,
    x: i32,
    y: i32,
    out: Out<'_>,
) -> Error {
    guarded(|| add(i, Region::Point((x, y)), out))
}
#[unsafe(no_mangle)]
extern "C" fn heif_region_get_point(
    s: Option<&Shape>,
    x: Option<&mut i32>,
    y: Option<&mut i32>,
) -> Error {
    guarded(|| {
        if x.is_none() || y.is_none() {
            return Err(NULL);
        }
        let Region::Point((a, b)) = s.ok_or(NULL)?.region else {
            return Err(BAD);
        };
        put(x, a);
        put(y, b);
        Ok(())
    })
}
#[unsafe(no_mangle)]
extern "C" fn heif_region_get_point_transformed(
    s: Option<&Shape>,
    id: u32,
    x: Option<&mut f64>,
    y: Option<&mut f64>,
) -> Error {
    guarded(|| {
        let s = s.ok_or(NULL)?;
        if x.is_none() || y.is_none() {
            return Err(NULL);
        }
        let Region::Point(p) = s.region else {
            return Err(BAD);
        };
        let (a, b) = s.transform(id)?.point(p);
        put(x, a);
        put(y, b);
        Ok(())
    })
}
macro_rules! rect {
    ($shape:ident,$origin:ident,$size:ident,$add:ident,$read:ident,$tr:ident) => {
        #[unsafe(no_mangle)]
        extern "C" fn $add(i: Option<&Item>, x: i32, y: i32, w: u32, h: u32, o: Out<'_>) -> Error {
            guarded(|| {
                add(
                    i,
                    Region::$shape {
                        $origin: (x, y),
                        $size: (w, h),
                    },
                    o,
                )
            })
        }
        #[unsafe(no_mangle)]
        extern "C" fn $read(
            s: Option<&Shape>,
            x: Option<&mut i32>,
            y: Option<&mut i32>,
            w: Option<&mut u32>,
            h: Option<&mut u32>,
        ) -> Error {
            guarded(|| {
                let Region::$shape {
                    $origin: (a, b),
                    $size: (c, d),
                } = s.ok_or(NULL)?.region
                else {
                    return Err(BAD);
                };
                put(x, a);
                put(y, b);
                put(w, c);
                put(h, d);
                Ok(())
            })
        }
        #[unsafe(no_mangle)]
        extern "C" fn $tr(
            s: Option<&Shape>,
            id: u32,
            x: Option<&mut f64>,
            y: Option<&mut f64>,
            w: Option<&mut f64>,
            h: Option<&mut f64>,
        ) -> Error {
            guarded(|| {
                let s = s.ok_or(NULL)?;
                let Region::$shape {
                    $origin: p,
                    $size: q,
                } = s.region
                else {
                    return Err(BAD);
                };
                let t = s.transform(id)?;
                let (a, b) = t.point(p);
                let (c, d) = t.extent(q);
                put(x, a);
                put(y, b);
                put(w, c);
                put(h, d);
                Ok(())
            })
        }
    };
}
rect!(
    Rectangle,
    origin,
    size,
    heif_region_item_add_region_rectangle,
    heif_region_get_rectangle,
    heif_region_get_rectangle_transformed
);
rect!(
    Ellipse,
    center,
    radii,
    heif_region_item_add_region_ellipse,
    heif_region_get_ellipse,
    heif_region_get_ellipse_transformed
);

macro_rules! path {
    ($kind:ident,$add:ident,$count:ident,$read:ident,$tr:ident) => {
        #[unsafe(no_mangle)]
        unsafe extern "C" fn $add(
            i: Option<&Item>,
            points: *const i32,
            n: i32,
            mut out: Out<'_>,
        ) -> Error {
            guarded(|| {
                if let Some(o) = out.as_deref_mut() {
                    *o = ptr::null_mut();
                }
                if n > 0 && points.is_null() {
                    return Err(NULL);
                }
                // heif_regions.cc accepts short paths in the authoring API.
                // Keep RegionWriter's minimum for persisted geometry because
                // region.cc rejects these shapes when reading a file.
                if !(0..=1_000_000).contains(&n) {
                    return Err(BAD);
                }
                // SAFETY: each point contains two consecutive signed coordinates.
                let coords = unsafe { array(points, n as usize * 2)? };
                add(
                    i,
                    Region::$kind(coords.chunks_exact(2).map(|a| (a[0], a[1])).collect()),
                    out,
                )
            })
        }
        get!($count, Shape, i32, 0, |s| match &s.region {
            Region::Polygon(v) | Region::Polyline(v) => v.len() as i32,
            _ => 0,
        });
        #[unsafe(no_mangle)]
        unsafe extern "C" fn $read(s: Option<&Shape>, out: *mut i32) -> Error {
            guarded(|| {
                let (Region::Polygon(v) | Region::Polyline(v)) = &s.ok_or(NULL)?.region else {
                    return Err(BAD);
                };
                if out.is_null() {
                    return Err(BAD);
                }
                for (i, &(a, b)) in v.iter().enumerate() {
                    // SAFETY: caller reserves two coordinates per queried point.
                    unsafe { out.cast::<[i32; 2]>().add(i).write([a, b]) }
                }
                Ok(())
            })
        }
        #[unsafe(no_mangle)]
        unsafe extern "C" fn $tr(s: Option<&Shape>, id: u32, out: *mut f64) -> Error {
            guarded(|| {
                let s = s.ok_or(NULL)?;
                let (Region::Polygon(v) | Region::Polyline(v)) = &s.region else {
                    return Err(BAD);
                };
                if out.is_null() {
                    return Err(BAD);
                }
                let t = s.transform(id)?;
                for (i, &p) in v.iter().enumerate() {
                    let (a, b) = t.point(p);
                    // SAFETY: caller reserves two coordinates per queried point.
                    unsafe { out.cast::<[f64; 2]>().add(i).write([a, b]) }
                }
                Ok(())
            })
        }
    };
}
path!(
    Polygon,
    heif_region_item_add_region_polygon,
    heif_region_get_polygon_num_points,
    heif_region_get_polygon_points,
    heif_region_get_polygon_points_transformed
);
path!(
    Polyline,
    heif_region_item_add_region_polyline,
    heif_region_get_polyline_num_points,
    heif_region_get_polyline_points,
    heif_region_get_polyline_points_transformed
);

#[unsafe(no_mangle)]
extern "C" fn heif_region_item_add_region_referenced_mask(
    i: Option<&Item>,
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    id: u32,
    out: Out<'_>,
) -> Error {
    guarded(|| {
        add(
            i,
            Region::ReferencedMask {
                origin: (x, y),
                size: (w, h),
                item_id: id,
            },
            out,
        )
    })
}
#[unsafe(no_mangle)]
extern "C" fn heif_region_get_referenced_mask_ID(
    s: Option<&Shape>,
    x: Option<&mut i32>,
    y: Option<&mut i32>,
    w: Option<&mut u32>,
    h: Option<&mut u32>,
    id: Option<&mut u32>,
) -> Error {
    guarded(|| {
        if x.is_none() || y.is_none() || w.is_none() || h.is_none() || id.is_none() {
            return Err(NULL);
        }
        let Region::ReferencedMask {
            origin: (a, b),
            size: (c, d),
            item_id,
        } = s.ok_or(NULL)?.region
        else {
            return Err(BAD);
        };
        put(x, a);
        put(y, b);
        put(w, c);
        put(h, d);
        put(id, item_id);
        Ok(())
    })
}
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_region_item_add_region_inline_mask_data(
    i: Option<&Item>,
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    data: *const u8,
    n: usize,
    mut out: Out<'_>,
) -> Error {
    guarded(|| {
        if let Some(o) = out.as_deref_mut() {
            *o = ptr::null_mut();
        }
        if data.is_null() {
            return Err(NULL);
        }
        if n == 0 || n as u64 != (u64::from(w) * u64::from(h)).div_ceil(8) {
            return Err(crate::error(
                2,
                136,
                c"Invalid inline mask geometry or length",
            ));
        }
        // SAFETY: n bytes of packed mask data are supplied for the call.
        let data = unsafe { array(data, n)? };
        add(
            i,
            Region::InlineMask {
                origin: (x, y),
                size: (w, h),
                data,
            },
            out,
        )
    })
}
#[unsafe(no_mangle)]
extern "C" fn heif_region_item_add_region_inline_mask(
    i: Option<&Item>,
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    img: Option<&Image>,
    out: Out<'_>,
) -> Error {
    guarded(|| {
        let (p, stride, bits, width, height) = img.ok_or(NULL)?.plane(0).ok_or(crate::error(
            5,
            2002,
            c"Inline mask image must have a Y channel",
        ))?;
        let len = width as usize * if bits > 8 { 2 } else { 1 };
        let bytes = p
            .chunks_exact(stride)
            .take(height as usize)
            .flat_map(|r| r[..len].iter().copied())
            .collect();
        let mask = MaskImage {
            width,
            height,
            bits: bits as u8,
            bytes,
        };
        add(
            i,
            Region::inline_mask((x, y), (w, h), &mask).map_err(Failure::from)?,
            out,
        )
    })
}
get!(
    heif_region_get_inline_mask_data_len,
    Shape,
    usize,
    0,
    |s| match &s.region {
        Region::InlineMask { data, .. } => data.len(),
        _ => 0,
    }
);
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_region_get_inline_mask_data(
    s: Option<&Shape>,
    x: Option<&mut i32>,
    y: Option<&mut i32>,
    w: Option<&mut u32>,
    h: Option<&mut u32>,
    out: *mut u8,
) -> Error {
    guarded(|| {
        if x.is_none() || y.is_none() || w.is_none() || h.is_none() || out.is_null() {
            return Err(NULL);
        }
        let Region::InlineMask {
            origin: (a, b),
            size: (c, d),
            data,
        } = &s.ok_or(NULL)?.region
        else {
            return Err(BAD);
        };
        put(x, *a);
        put(y, *b);
        put(w, *c);
        put(h, *d);
        // SAFETY: capacity was obtained from the mask data length query.
        unsafe {
            list(out, data.len(), data);
        }
        Ok(())
    })
}
#[unsafe(no_mangle)]
extern "C" fn heif_region_get_mask_image(
    s: Option<&Shape>,
    x: Option<&mut i32>,
    y: Option<&mut i32>,
    w: Option<&mut u32>,
    h: Option<&mut u32>,
    out: Option<&mut *mut Image>,
) -> Error {
    guarded(|| {
        let s = s.ok_or(NULL)?;
        let (origin, size) = match s.region {
            Region::InlineMask { origin, size, .. }
            | Region::ReferencedMask { origin, size, .. } => {
                if x.is_none() || y.is_none() || w.is_none() || h.is_none() || out.is_none() {
                    return Err(NULL);
                }
                (origin, size)
            }
            _ => return Err(BAD),
        };
        put(x, origin.0);
        put(y, origin.1);
        put(w, size.0);
        put(h, size.1);
        if let Some(out) = out {
            *out = ptr::null_mut();
            // Inline bits are self-contained even before the container is serialized.
            if matches!(s.region, Region::ReferencedMask { item_id: 0, .. }) {
                return Err(Failure::NoItem.into());
            }
            let mask = if matches!(s.region, Region::InlineMask { .. }) {
                s.region.expand_inline_mask().map_err(Failure::from)?
            } else {
                heif_sequence::decode_region_mask(&s.data, &s.region)
                    .map_err(|_| Failure::Decode)?
            };
            let plane = crate::decode::Plane {
                channel: 0,
                width: mask.width,
                height: mask.height,
                bits: mask.bits.into(),
                range: mask.bits.into(),
                pixels: mask.bytes,
            };
            *out = owned(Image::new(crate::decode::Output {
                nclx: None,
                colorspace: 2,
                chroma: 0,
                premultiplied: false,
                planes: vec![plane],
            })?)
        }
        Ok(())
    })
}
