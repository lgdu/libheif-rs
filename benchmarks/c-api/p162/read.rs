// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;

fn checked(family: &str, key: i32) -> Context {
    Context::from(&fixture(family, &[key]))
}

#[test]
fn alpha_composite_decode_105_yuv_and_rgb() {
    for name in ["simple_osm_tile_alpha.avif", "with-alpha-512x512.heic"] {
        let c = Context::open(name);
        let h = c.primary();
        let options = Options::new();
        // SAFETY: temporary extension is borrowed only during synchronous decode.
        unsafe {
            assert_ne!(heif_image_handle_has_alpha_channel(h.0), 0);
            let ext = heif_color_conversion_options_ext_alloc();
            assert!(!ext.is_null());
            (*ext).background_red = 65535;
            (*ext).background_green = 65535;
            (*ext).background_blue = 65535;
            (*ext).secondary_background_red = 32768;
            (*ext).secondary_background_green = 32768;
            (*ext).secondary_background_blue = 32768;
            (*ext).checkerboard_square_size = 16;
            (*options.0).color_conversion_options_ext = ext;
            let checker = heif_alpha_composition_mode_checkerboard;
            let solid = heif_alpha_composition_mode_solid_color;
            for (layout, mode) in [
                (YUV, checker),
                (YUV, solid),
                ((YUV.0, heif_chroma_444), solid),
                (RGB, checker),
            ] {
                (*ext).alpha_composition_mode = mode;
                let img = h.decode(layout, None, Some(&options)).unwrap();
                assert_eq!(
                    (
                        heif_image_get_colorspace(img.0),
                        heif_image_get_chroma_format(img.0)
                    ),
                    layout
                );
                assert_eq!(heif_image_has_channel(img.0, heif_channel_Alpha), 0);
                let c = if layout == RGB {
                    heif_channel_interleaved
                } else {
                    heif_channel_Y
                };
                assert_eq!(
                    (
                        heif_image_get_width(img.0, c),
                        heif_image_get_height(img.0, c)
                    ),
                    h.size()
                );
            }
            (*options.0).color_conversion_options_ext = null_mut();
            heif_color_conversion_options_ext_free(ext);
        }
    }
}

#[test]
fn clap_decode_42_crop_and_uncropped() {
    for name in [
        "clap_cropped.heic",
        "clap_cropped.avif",
        "clap_cropped_irot_imir.avif",
    ] {
        let c = Context::open(name);
        let h = c.primary();
        assert_eq!(h.size(), (64, 64));
        assert_eq!(h.decode(NATIVE, None, None).unwrap().size(), (64, 64));
        let opt = Options::new();
        // SAFETY: test owns the options.
        unsafe { (*opt.0).ignore_transformations = 1 };
        assert_eq!(
            h.decode(NATIVE, None, Some(&opt)).unwrap().size(),
            (256, 256)
        );
    }
}
#[test]
fn clap_decode_116_conformance_window() {
    let c = Context::open("conformance_window_padding.heic");
    let h = c.primary();
    assert_eq!(h.size(), (1, 1));
    assert_eq!(h.decode(NATIVE, None, None).unwrap().size(), (1, 1));
}
#[test]
fn decoded_bit_depth_mismatch_178_native_and_rgb() {
    for fmt in [heif_compression_HEVC, heif_compression_AV1] {
        let c = Context::from(&fixture("depth", &[fmt as i32, 0]));
        let h = c.primary();
        let image = h.decode(NATIVE, None, None).unwrap();
        let claim = Context::from(&fixture("depth", &[fmt as i32, 1]));
        let changed = claim.primary();
        // SAFETY: all handles and planes remain live during queries.
        unsafe {
            assert_eq!(heif_image_handle_get_luma_bits_per_pixel(h.0), 8);
            assert_eq!(
                heif_image_get_bits_per_pixel_range(image.0, heif_channel_Y),
                8
            );
            assert_eq!(heif_image_handle_get_luma_bits_per_pixel(changed.0), 10);
        }
        for layout in [NATIVE, RGB] {
            assert!(changed.decode(layout, None, None).is_err());
        }
    }
}
#[test]
fn derived_images_shared_input_threads_265_jpeg2000() {
    plugins();
    for kind in 0..3 {
        let c = checked("j2k", kind);
        // SAFETY: the context has not started decoding.
        unsafe {
            heif_context_set_max_decoding_threads(c.0, 4);
        }
        let h = c.primary();
        // SAFETY: borrowed live handle.
        assert_eq!(unsafe { heif_image_handle_get_luma_bits_per_pixel(h.0) }, 8);
        assert_eq!(h.decode(NATIVE, None, None).unwrap().size(), (512, 512));
        detail(271, ["iovl", "iden", "grid"][kind as usize]);
    }
}

#[test]
fn error_item_decode_183_unavailable_depth() {
    let c = checked("error", 1);
    let h = c.primary();
    let mut out = null_mut();
    let mut id = 0;
    // SAFETY: one ID and one writable handle are requested.
    unsafe {
        assert_eq!(heif_image_handle_get_number_of_depth_images(h.0), 1);
        assert_eq!(
            heif_image_handle_get_list_of_depth_image_IDs(h.0, &mut id, 1),
            1
        );
        assert_ne!(
            heif_image_handle_get_depth_image_handle(h.0, id, &mut out).code,
            0
        );
    }
    assert!(out.is_null());
}
#[test]
fn error_item_decode_213_unavailable_alpha() {
    let c = checked("error", 0);
    let h = c.primary();
    // Both ignoring the auxiliary and reporting a decode error are permitted.
    // In either case Handle::decode checks the output pointer contract.
    if let Ok(image) = h.decode(NATIVE, None, None) {
        assert_eq!(image.size(), h.size())
    }
}

#[test]
fn iden_declared_size_171_mismatch() {
    let c = checked("iden", 16);
    let e = c.primary().decode(NATIVE, None, None).unwrap_err();
    assert_eq!(
        (e.code, e.subcode),
        (heif_error_Invalid_input, heif_suberror_Invalid_image_size)
    );
}
#[test]
fn iden_declared_size_200_equal() {
    let c = checked("iden", 8);
    assert_eq!(
        c.primary().decode(NATIVE, None, None).unwrap().size(),
        (8, 8)
    );
}

#[test]
fn grid_tile_missing_398_absent() {
    let c = checked("grid", 0);
    let e = c.primary().decode(YUV, Some((0, 0)), None).unwrap_err();
    assert_eq!(
        (e.code, e.subcode),
        (heif_error_Invalid_input, heif_suberror_Missing_grid_images)
    );
}
#[test]
fn grid_tile_missing_433_coordinate() {
    let c = checked("grid", 0);
    assert_eq!(
        c.primary()
            .decode(YUV, Some((1, 0)), None)
            .unwrap_err()
            .code,
        heif_error_Usage_error
    );
}
#[test]
fn grid_tile_missing_471_rotation() {
    let c = checked("grid", 1);
    let h = c.primary();
    let t = h.tiling(true);
    assert_eq!((t.num_columns, t.num_rows), (1, 2));
    let mut id = 0;
    // SAFETY: output slot owns the returned ID.
    unsafe {
        assert_eq!(
            heif_image_handle_get_grid_image_tile_id(h.0, 1, 1, 0, &mut id).code,
            heif_error_Usage_error
        );
        check(heif_image_handle_get_grid_image_tile_id(
            h.0, 1, 0, 1, &mut id,
        ));
    }
    assert_eq!(
        h.decode(YUV, Some((1, 0)), None).unwrap_err().code,
        heif_error_Usage_error
    );
}
#[test]
fn grid_tile_missing_527_underlying_error() {
    let c = checked("grid", 2);
    let e = c.primary().decode(NATIVE, None, None).unwrap_err();
    assert_eq!(
        (e.code, e.subcode),
        (heif_error_Invalid_input, heif_suberror_End_of_data)
    );
}
#[test]
fn grid_tile_missing_571_missing_decoder() {
    let c = checked("grid", 2);
    let h = c.primary();
    let opt = Options::new();
    // SAFETY: static C string remains available through decode.
    unsafe { (*opt.0).decoder_id = c"nonexistent-decoder".as_ptr() };
    let e = h.decode(NATIVE, None, Some(&opt)).unwrap_err();
    assert_eq!(e.code, heif_error_Plugin_loading_error);
    assert!(message(e).contains("No decoder with that ID found"));
}

fn graph(family: &str, line: i32, id: u32) -> Result<Image, heif_error> {
    let c = Context::new();
    // SAFETY: no decode in progress on this fresh context.
    unsafe { heif_context_set_max_decoding_threads(c.0, 4) };
    let e = c.read(&fixture(family, &[line]));
    if e.code != 0 {
        return Err(e);
    }
    c.try_handle(Some(id))?.decode(NATIVE, None, None)
}
fn parallel(line: i32) {
    assert_eq!(
        graph("parallel", line, 1).unwrap_err().code,
        heif_error_Invalid_input
    );
}
#[test]
fn alpha_cycle_deadlock_270_cycle() {
    assert_eq!(
        graph("alpha", 270, 1).unwrap_err().code,
        heif_error_Invalid_input
    );
}
#[test]
fn alpha_cycle_deadlock_291_no_cycle() {
    graph("alpha", 291, 1).unwrap();
}
#[test]
fn parallel_grid_deadlock_299_mutual_alpha() {
    parallel(299)
}
#[test]
fn parallel_grid_deadlock_322_mutual_grid() {
    parallel(322)
}
#[test]
fn parallel_grid_deadlock_345_indirect() {
    parallel(345)
}
#[test]
fn parallel_grid_deadlock_367_reverse() {
    parallel(367)
}
#[test]
fn parallel_grid_deadlock_385_two_tiles() {
    graph("parallel", 385, 1).unwrap();
}
#[test]
fn parallel_grid_deadlock_404_skipped() {
    let img = graph("parallel", 404, 1).unwrap();
    assert_eq!(img.plane(heif_channel_Y, 64, 32, 1)[0], 0x7f);
    // SAFETY: query-only count.
    assert_eq!(
        unsafe { heif_image_get_decoding_warnings(img.0, 0, null_mut(), 0) },
        1
    );
}
#[test]
fn parallel_grid_deadlock_443_id_zero() {
    let img = graph("parallel", 443, 1).unwrap();
    let y = img.plane(heif_channel_Y, 64, 32, 1);
    assert_eq!((y[0], y[32]), (0x5a, 0x7f));
}
#[test]
fn parallel_grid_deadlock_481_sibling() {
    graph("parallel", 481, 4).unwrap();
    parallel(481);
}
#[test]
fn parallel_grid_deadlock_522_nested_miaf() {
    parallel(522)
}
#[test]
fn parallel_grid_deadlock_536_nested() {
    graph("parallel", 536, 1).unwrap();
}
#[test]
fn parallel_grid_deadlock_566_aux_miaf() {
    parallel(566)
}
#[test]
fn parallel_grid_deadlock_579_aux() {
    graph("parallel", 579, 1).unwrap();
}
#[test]
fn parallel_grid_deadlock_592_aux_grid() {
    parallel(592)
}

fn transforms(
    chain: i32,
    per: i32,
    base: i32,
    kind: i32,
    ignore: bool,
    unlimited: bool,
) -> (u32, u32) {
    let c = Context::new();
    let opt = Options::new();
    // SAFETY: test owns the options and context. Only the known upstream
    // synthetic fixture is decoded with these settings.
    unsafe {
        if unlimited {
            check(heif_context_set_security_limits(
                c.0,
                heif_get_disabled_security_limits(),
            ))
        }
        (*opt.0).ignore_transformations = ignore.into();
    }
    check(c.read(&fixture("mirror", &[chain, per, base, kind])));
    match c.primary().decode(NATIVE, None, Some(&opt)) {
        Ok(_) => (0, 0),
        Err(e) => (e.code, e.subcode),
    }
}
#[test]
fn transformation_amplification_219_once() {
    for n in [0, 1, 4] {
        assert_eq!(transforms(n, 1, 1, 0, false, false), (0, 0));
    }
}
#[test]
fn transformation_amplification_226_identical() {
    assert_eq!(transforms(100, 0, 1, 0, false, false), (0, 0));
}
#[test]
fn transformation_amplification_231_duplicate() {
    for (line, n, per, base, kind, disabled) in [
        (232, 0, 0, 2, 0, false),
        (238, 1, 2, 0, 0, false),
        (244, 0, 0, 2, 1, false),
        (250, 0, 0, 2, 2, false),
        (256, 0, 0, 2, 0, true),
    ] {
        assert_eq!(
            transforms(n, per, base, kind, false, disabled),
            (heif_error_Invalid_input, heif_suberror_Invalid_property)
        );
        detail(line, "reject");
    }
}
#[test]
fn transformation_amplification_265_sum() {
    assert_eq!(transforms(31, 1, 1, 0, false, false), (0, 0));
    assert_eq!(
        transforms(32, 1, 1, 0, false, false),
        (
            heif_error_Invalid_input,
            heif_suberror_Security_limit_exceeded
        )
    );
}
#[test]
fn transformation_amplification_273_ignored() {
    assert_eq!(transforms(100, 1, 1, 0, true, false), (0, 0));
}
#[test]
fn transformation_amplification_278_unlimited() {
    assert_eq!(transforms(100, 1, 1, 0, false, true), (0, 0));
}

#[test]
fn mini_decode_51_handle() {
    for name in ["simple_osm_tile_alpha.avif", "simple_osm_tile_meta.avif"] {
        let c = Context::open(name);
        let h = c.primary();
        assert_eq!(h.size(), (256, 256));
        // SAFETY: live handle.
        unsafe {
            assert_eq!(
                (
                    heif_image_handle_get_ispe_width(h.0),
                    heif_image_handle_get_ispe_height(h.0)
                ),
                (256, 256)
            );
        }
        detail(56, name);
    }
}
#[test]
fn mini_decode_109_planes() {
    let c = Context::open("lightning_mini.heif");
    let img = c
        .primary()
        .decode((YUV.0, heif_chroma_444), None, None)
        .unwrap();
    assert_eq!(img.size(), (256, 256));
    // SAFETY: read-only queries.
    unsafe {
        for chan in [heif_channel_Y, heif_channel_Cb, heif_channel_Cr] {
            assert_eq!(heif_image_has_channel(img.0, chan), 1);
            assert_eq!(heif_image_get_bits_per_pixel(img.0, chan), 8);
            assert_eq!(heif_image_get_bits_per_pixel_range(img.0, chan), 8);
            img.plane(chan, 256, 256, 1);
        }
        for chan in CHANNELS
            .into_iter()
            .chain([heif_channel_Alpha, heif_channel_interleaved])
        {
            assert_eq!(heif_image_has_channel(img.0, chan), 0);
        }
    }
}
fn mini_limits(line: usize, block: u64, total: u64, ok: bool) {
    for name in [
        "lightning_mini.heif",
        "simple_osm_tile_meta.avif",
        "simple_osm_tile_alpha.avif",
        "mini_size_zero.avif",
    ] {
        let c = Context::new();
        // SAFETY: modify a local copy before the first read.
        let e = unsafe {
            let mut limits = *heif_context_get_security_limits(c.0);
            if block > 0 {
                limits.max_memory_block_size = block
            }
            if total > 0 {
                limits.max_total_memory = total
            }
            check(heif_context_set_security_limits(c.0, &limits));
            heif_context_read_from_file(c.0, file(name).as_ptr(), null())
        };
        if ok {
            check(e);
            c.primary();
        } else {
            assert_eq!(
                (e.code, e.subcode),
                (
                    heif_error_Memory_allocation_error,
                    heif_suberror_Security_limit_exceeded
                )
            );
            assert!(message(e).contains("MinimizedImageBox"));
        }
        detail(line, name);
    }
}
#[test]
fn mini_security_limits_87_block() {
    mini_limits(89, 1024, 0, false)
}
#[test]
fn mini_security_limits_104_total() {
    mini_limits(106, 0, 1024, false)
}
#[test]
fn mini_security_limits_121_sufficient() {
    mini_limits(123, 65536, 262144, true)
}
