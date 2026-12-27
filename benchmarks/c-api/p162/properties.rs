// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;

fn with_options(c: &Context, i: &Image, fmt: heif_compression_format, no_nclx: bool) -> Handle {
    let enc = c.encoder(fmt);
    let mut h = null_mut();
    // SAFETY: fully owned encoder and options survive through image submission.
    unsafe {
        let opt = Encoding(heif_encoding_options_alloc());
        assert!(!opt.0.is_null());
        (*opt.0).macOS_compatibility_workaround = 0;
        (*opt.0).macOS_compatibility_workaround_no_nclx_profile = no_nclx as u8;
        (*opt.0).image_orientation = heif_orientation_normal;
        check(heif_context_encode_image(c.0, i.0, enc.0, opt.0, &mut h));
    }
    assert!(!h.is_null());
    Handle(h)
}
fn projection(value: heif_omaf_image_projection, via_image: bool) {
    let c = Context::new();
    let img = Image::rgb();
    // SAFETY: only the owned image/handle is changed. Check both the handle
    // and the decoded image in a separately reopened context.
    unsafe {
        assert_eq!(
            heif_image_get_omaf_image_projection(img.0),
            heif_omaf_image_projection_flat
        );
        if via_image {
            heif_image_set_omaf_image_projection(img.0, value);
            assert_eq!(heif_image_get_omaf_image_projection(img.0), value);
        }
        let handle = with_options(&c, &img, heif_compression_HEVC, true);
        if !via_image {
            heif_image_handle_set_omaf_image_projection(handle.0, value)
        }
        assert_eq!(heif_image_handle_get_omaf_image_projection(handle.0), value);
        let r = c.write();
        let h = r.primary();
        assert_eq!(heif_image_handle_get_omaf_image_projection(h.0), value);
        let output = h.decode(NATIVE, None, None).unwrap();
        assert_eq!(heif_image_get_omaf_image_projection(output.0), value);
    }
}
#[test]
fn omaf_140_handle() {
    projection(heif_omaf_image_projection_equirectangular, false)
}
#[test]
fn omaf_146_cube_handle() {
    projection(heif_omaf_image_projection_cube_map, false)
}
#[test]
fn omaf_152_image() {
    projection(heif_omaf_image_projection_equirectangular, true)
}
#[test]
fn omaf_158_cube_image() {
    projection(heif_omaf_image_projection_cube_map, true)
}

#[test]
fn text_53_languages() {
    let c = Context::new();
    let h = with_options(
        &c,
        &Image::yuv(1280, 1024, 8),
        heif_compression_uncompressed,
        false,
    );
    let strings = [(c"first string", c"en-AU"), (c"a second string", c"en-UK")];
    // SAFETY: text body and language buffers are static. Returned strings,
    // items and arrays are owned until the corresponding release calls.
    unsafe {
        for (n, (body, locale)) in strings.iter().enumerate() {
            let mut t = null_mut();
            let mut pid = 0;
            check(heif_image_handle_add_text_item(
                h.0,
                c"text/plain".as_ptr(),
                body.as_ptr(),
                &mut t,
            ));
            let item = Text(t);
            check(heif_text_item_set_extended_language(
                item.0,
                locale.as_ptr(),
                if n == 0 { null_mut() } else { &mut pid },
            ));
            if n == 1 {
                assert_ne!(pid, 0);
            }
        }
        let read = c.write();
        let out = read.primary();
        assert_eq!(heif_image_handle_get_number_of_text_items(out.0), 2);
        let mut ids = [0; 3];
        for k in [1, 3, 2] {
            assert_eq!(
                heif_image_handle_get_list_of_text_item_ids(out.0, ids.as_mut_ptr(), k),
                k.min(2)
            )
        }
        for (id, (body, locale)) in ids.into_iter().zip(strings) {
            let mut t = null_mut();
            check(heif_context_get_text_item(read.0, id, &mut t));
            let t = Text(t);
            assert_eq!(heif_text_item_get_id(t.0), id);
            assert_eq!(
                heif_item_get_item_type(read.0, id),
                u32::from_be_bytes(*b"mime")
            );
            assert_eq!(
                string(heif_item_get_mime_item_content_type(read.0, id)),
                "text/plain"
            );
            let p = heif_text_item_get_content(t.0);
            assert_eq!(string(p), body.to_str().unwrap());
            heif_string_release(p);
            let mut v = null_mut();
            check(heif_item_get_property_extended_language(read.0, id, &mut v));
            assert_eq!(string(v), locale.to_str().unwrap());
            heif_string_release(v);
        }
    }
}
impl Timestamp {
    fn new(value: u64, modified: u8) -> Self {
        // SAFETY: newly allocated packet is writable.
        unsafe {
            let ptr = heif_tai_timestamp_packet_alloc();
            assert!(!ptr.is_null());
            (*ptr).tai_timestamp = value;
            (*ptr).synchronization_state = 1;
            (*ptr).timestamp_generation_failure = 0;
            (*ptr).timestamp_is_modified = modified;
            Self(ptr)
        }
    }
    fn verify(self, value: u64, modified: u8) {
        assert!(!self.0.is_null());
        // SAFETY: live owned packet.
        let t = unsafe { &*self.0 };
        assert_eq!(
            (
                t.tai_timestamp,
                t.synchronization_state,
                t.timestamp_generation_failure,
                t.timestamp_is_modified
            ),
            (value, 1, 0, modified)
        );
    }
    fn item(c: &Context, id: u32) -> Self {
        let mut p = null_mut();
        // SAFETY: fresh copy.
        check(unsafe { heif_item_get_property_tai_timestamp(c.0, id, &mut p) });
        Self(p)
    }
    fn image(i: &Image) -> Self {
        let mut p = null_mut();
        // SAFETY: fresh copy.
        check(unsafe { heif_image_get_tai_timestamp(i.0, &mut p) });
        Self(p)
    }
}
#[test]
fn tai_32_clock_and_time() {
    let c = Context::new();
    let h = c.encode(&Image::rgb(), &c.encoder(heif_compression_HEVC));
    let timestamp = 1234567890;
    let kind = heif_tai_clock_info_clock_type_synchronized_to_atomic_source as u8;
    // SAFETY: properties are copied during set. Release both originals before writing.
    unsafe {
        let clk = Clock(heif_tai_clock_info_alloc());
        assert!(!clk.0.is_null());
        (*clk.0).clock_resolution = 1000;
        (*clk.0).clock_drift_rate = 123;
        (*clk.0).clock_type = kind;
        (*clk.0).time_uncertainty = 999;
        check(heif_item_set_property_tai_clock_info(
            c.0,
            h.id(),
            clk.0,
            null_mut(),
        ));
        assert_ne!(
            heif_item_set_property_tai_clock_info(c.0, h.id(), clk.0, null_mut()).code,
            0
        );
        let t = Timestamp::new(timestamp, 0);
        check(heif_item_set_property_tai_timestamp(
            c.0,
            h.id(),
            t.0,
            null_mut(),
        ));
        assert_ne!(
            heif_item_set_property_tai_timestamp(c.0, h.id(), t.0, null_mut()).code,
            0
        );
    }
    let r = c.write();
    let out = r.primary();
    // SAFETY: readback returns a newly allocated clock structure.
    unsafe {
        let mut p = null_mut();
        check(heif_item_get_property_tai_clock_info(r.0, out.id(), &mut p));
        assert!(!p.is_null());
        let clk = Clock(p);
        let a = &*clk.0;
        assert_eq!(
            (
                a.clock_resolution,
                a.clock_drift_rate,
                a.clock_type,
                a.time_uncertainty
            ),
            (1000, 123, kind, 999)
        );
    }
    Timestamp::item(&r, out.id()).verify(timestamp, 0);
    Timestamp::image(&out.decode(NATIVE, None, None).unwrap()).verify(timestamp, 0);
}
#[test]
fn tai_180_transcode() {
    let ts = 0x0123456789abcdef;
    let i = Image::rgb();
    // SAFETY: packet copied by setter.
    check(unsafe { heif_image_set_tai_timestamp(i.0, Timestamp::new(ts, 1).0) });
    let encode = |i: &Image, twice: bool| {
        let c = Context::new();
        let enc = c.encoder(heif_compression_AV1);
        let h = c.encode(i, &enc);
        Timestamp::item(&c, h.id()).verify(ts, 1);
        Timestamp::image(i).verify(ts, 1);
        if twice {
            c.encode(i, &enc);
        }
        c
    };
    let image = {
        let ctx = encode(&i, true).write();
        ctx.primary().decode(NATIVE, None, None).unwrap()
    };
    Timestamp::image(&image).verify(ts, 1);
    encode(&image, false);
}

#[test]
fn region_37_absent() {
    let c = Context::open("uncompressed_comp_RGB.heif");
    let h = c.primary();
    // SAFETY: live handle.
    assert_eq!(
        unsafe { heif_image_handle_get_number_of_region_items(h.0) },
        0
    );
}
fn regions(h: &Handle, w: u32, height: u32) -> RegionItem {
    let mut p = null_mut();
    // SAFETY: output uniquely transferred.
    check(unsafe { heif_image_handle_add_region_item(h.0, w, height, &mut p) });
    assert!(!p.is_null());
    RegionItem(p)
}
#[test]
fn region_803_extent() {
    let c = Context::new();
    let h = c.encode(&Image::yuv(64, 64, 8), &c.encoder(heif_compression_AV1));
    let r = regions(&h, 64, 64);
    let mut bytes = [0u8; 32];
    bytes[0] = 0x80;
    bytes[23] = 1;
    // SAFETY: non-null input spans are all within the 32-byte allocation.
    // Output slots are independent, mask sizes are checked before access.
    unsafe {
        for (w, h, len) in [
            (64, 3, 1),
            (64, 3, 23),
            (0, 3, 24),
            (64, 0, 24),
            (64, 3, 32),
            (64, 3, 0),
        ] {
            let mut v = null_mut();
            let (p, n) = if len == 0 {
                (null(), 24)
            } else {
                (bytes.as_ptr(), len)
            };
            assert_ne!(
                heif_region_item_add_region_inline_mask_data(r.0, 20, 50, w, h, p, n, &mut v).code,
                0
            );
            assert!(v.is_null());
        }
        assert_eq!(heif_region_item_get_number_of_regions(r.0), 0);
        let (mut x, mut y, mut w, mut ht) = (0, 0, 0, 0);
        for (index, data) in [&bytes[..24], &[0xaa; 24]].into_iter().enumerate() {
            let mut p = null_mut();
            check(heif_region_item_add_region_inline_mask_data(
                r.0,
                20,
                50,
                64,
                3,
                data.as_ptr(),
                24,
                &mut p,
            ));
            assert!(!p.is_null());
            let reg = Region(p);
            assert_eq!(heif_region_get_inline_mask_data_len(reg.0), 24);
            if index == 0 {
                let mut mask = null_mut();
                check(heif_region_get_mask_image(
                    reg.0, &mut x, &mut y, &mut w, &mut ht, &mut mask,
                ));
                assert_eq!((x, y, w, ht), (20, 50, 64, 3));
                let plane = Image(mask).plane(heif_channel_Y, 64, 3, 1);
                assert_eq!(
                    [plane[0], plane[1], plane[190], plane[191]],
                    [255, 0, 0, 255]
                );
            }
        }
        check(heif_region_item_add_region_point(r.0, 5, 7, null_mut()));
        let read = c.write();
        let out = read.primary();
        assert_eq!(heif_image_handle_get_number_of_region_items(out.0), 1);
        let mut id = 0;
        assert_eq!(
            heif_image_handle_get_list_of_region_item_ids(out.0, &mut id, 1),
            1
        );
        let mut p = null_mut();
        check(heif_context_get_region_item(read.0, id, &mut p));
        let item = RegionItem(p);
        assert_eq!(heif_region_item_get_number_of_regions(item.0), 3);
        let mut list = [null_mut(); 3];
        assert_eq!(
            heif_region_item_get_list_of_regions(item.0, list.as_mut_ptr(), 3),
            3
        );
        for r in &list[..2] {
            assert_eq!(heif_region_get_type(*r), heif_region_type_inline_mask);
            assert_eq!(heif_region_get_inline_mask_data_len(*r), 24);
        }
        let mut data = [0u8; 24];
        check(heif_region_get_inline_mask_data(
            list[1],
            &mut x,
            &mut y,
            &mut w,
            &mut ht,
            data.as_mut_ptr(),
        ));
        assert_eq!((x, y, w, ht), (20, 50, 64, 3));
        assert_eq!(data, [0xaa; 24]);
        assert_eq!(heif_region_get_type(list[2]), heif_region_type_point);
        check(heif_region_get_point(list[2], &mut x, &mut y));
        assert_eq!((x, y), (5, 7));
        heif_region_release_many(list.as_ptr().cast(), 3);
    }
}
#[test]
fn region_979_points() {
    let c = Context::open("rainbow-451x461.heic");
    let h = c.primary();
    let r = regions(&h, 451, 461);
    let points = [10, 20, 30, 20, 30, 40];
    // SAFETY: same API argument set as upstream. The sentinel is only an
    // initial slot value. Positive counts use a valid buffer or the null test.
    unsafe {
        for (polygon, f) in [
            (
                true,
                heif_region_item_add_region_polygon as unsafe extern "C" fn(_, _, _, _) -> _,
            ),
            (false, heif_region_item_add_region_polyline),
        ] {
            for (count, p, sub) in [
                (-1, points.as_ptr(), heif_suberror_Invalid_parameter_value),
                (
                    i32::MIN,
                    points.as_ptr(),
                    heif_suberror_Invalid_parameter_value,
                ),
                (
                    if polygon { 3 } else { 2 },
                    null(),
                    heif_suberror_Null_pointer_argument,
                ),
            ] {
                let mut out = std::ptr::NonNull::<heif_region>::dangling().as_ptr();
                let e = f(r.0, p, count, &mut out);
                assert_eq!((e.code, e.subcode), (heif_error_Usage_error, sub));
                assert!(out.is_null());
                assert_eq!(f(r.0, p, count, null_mut()).code, heif_error_Usage_error);
            }
        }
        assert_eq!(heif_region_item_get_number_of_regions(r.0), 0);
        let mut p = null_mut();
        check(heif_region_item_add_region_polygon(
            r.0,
            points.as_ptr(),
            3,
            &mut p,
        ));
        let poly = Region(p);
        assert_eq!(heif_region_get_type(poly.0), heif_region_type_polygon);
        assert_eq!(heif_region_get_polygon_num_points(poly.0), 3);
        let mut out = [0; 6];
        check(heif_region_get_polygon_points(poly.0, out.as_mut_ptr()));
        assert_eq!(out, points);
        check(heif_region_item_add_region_polyline(
            r.0,
            points.as_ptr(),
            2,
            &mut p,
        ));
        let line = Region(p);
        assert_eq!(heif_region_get_type(line.0), heif_region_type_polyline);
        assert_eq!(heif_region_get_polyline_num_points(line.0), 2);
        assert_eq!(heif_region_item_get_number_of_regions(r.0), 2);
    }
}
