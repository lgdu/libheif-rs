// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;

fn ispe(codec: u32) {
    for (orientation, w, h) in [
        (heif_orientation_normal, 121, 99),
        (heif_orientation_rotate_180, 121, 99),
        (heif_orientation_rotate_90_cw, 121, 99),
        (heif_orientation_rotate_90_cw, 120, 100),
    ] {
        let c = Context::new();
        let enc = c.encoder(codec);
        let i = Image::yuv(w, h, 8);
        // SAFETY: writable encoding options, live encoder and image.
        unsafe {
            let opt = Encoding(heif_encoding_options_alloc());
            assert!(!opt.0.is_null());
            (*opt.0).macOS_compatibility_workaround = 0;
            (*opt.0).macOS_compatibility_workaround_no_nclx_profile = 0;
            (*opt.0).image_orientation = orientation;
            let mut out = null_mut();
            check(heif_context_encode_image(c.0, i.0, enc.0, opt.0, &mut out));
            let hnd = Handle(out);
            let add = i32::from(codec == heif_compression_HEVC && w % 2 != 0);
            assert!(heif_image_handle_get_ispe_width(hnd.0) >= w + add);
            assert!(heif_image_handle_get_ispe_height(hnd.0) >= h + add);
        }
    }
}
#[test]
fn encode_145_hevc() {
    ispe(heif_compression_HEVC)
}
#[test]
fn encode_157_av1() {
    ispe(heif_compression_AV1)
}
#[test]
fn encode_170_oversize() {
    let c = Context::new();
    let i = Image::new(16384, 8705, MONO);
    // SAFETY: original oversized canary, only plane allocation and encoder
    // admission are queried. No out-of-range pixel access.
    unsafe {
        let mut d = null();
        let mut p = null_mut();
        let mut h = null_mut();
        assert_eq!(
            heif_get_encoder_descriptors(heif_compression_HEVC, c"x265".as_ptr(), &mut d, 1),
            1
        );
        check(heif_context_get_encoder(c.0, d, &mut p));
        let enc = Encoder(p);
        check(heif_image_add_plane(i.0, heif_channel_Y, 16384, 8705, 8));
        let e = heif_context_encode_image(c.0, i.0, enc.0, null(), &mut h);
        assert_eq!(
            (e.code, e.subcode),
            (heif_error_Encoding_error, heif_suberror_Encoder_encoding)
        );
        assert!(h.is_null());
    }
}
#[test]
fn encode_259_thumbnail_bounds() {
    let c = Context::new();
    let enc = c.encoder(heif_compression_HEVC);
    let mut img = Image::new(64, 64, MONO);
    img.add(heif_channel_Y, 64, 64, 8, |_, _| 128);
    let h = c.encode(&img, &enc);
    let mut out = h.0;
    // SAFETY: only the new output slot may be updated.
    unsafe {
        check(heif_context_encode_thumbnail(
            c.0,
            img.0,
            h.0,
            enc.0,
            null(),
            64,
            &mut out,
        ));
        assert!(out.is_null());
        check(heif_context_encode_thumbnail(
            c.0,
            img.0,
            h.0,
            enc.0,
            null(),
            32,
            &mut out,
        ));
    }
    assert!(!out.is_null());
    assert_eq!(Handle(out).size(), (32, 32));
}

fn source(yuv: bool) -> Image {
    if yuv {
        let mut i = Image::new(451, 461, YUV);
        i.add(heif_channel_Y, 451, 461, 8, |x, _| {
            (30 + x * 200 / 451) as u16
        });
        i.add(heif_channel_Cb, 226, 231, 8, |_, _| 80);
        i.add(heif_channel_Cr, 226, 231, 8, |_, _| 200);
        i
    } else {
        let i = Image::new(451, 461, RGB);
        // SAFETY: write only the 451 interleaved triplets on each of the 461 rows.
        unsafe {
            check(heif_image_add_plane(
                i.0,
                heif_channel_interleaved,
                451,
                461,
                8,
            ));
            let mut stride = 0;
            let p = heif_image_get_plane2(i.0, heif_channel_interleaved, &mut stride);
            assert!(!p.is_null() && stride >= 451 * 3);
            for y in 0..461 {
                let row = slice::from_raw_parts_mut(p.add(y * stride), 451 * 3);
                for (x, rgb) in row.chunks_exact_mut(3).enumerate() {
                    rgb.copy_from_slice(&gradient(x, y));
                }
            }
        }
        i
    }
}
fn gradient(x: usize, y: usize) -> [u8; 3] {
    [(30 + x * 200 / 451) as u8, (30 + y * 200 / 461) as u8, 128]
}
fn grid(format: u32, yuv: bool, incremental: bool) {
    let c = Context::new();
    let enc = c.encoder(format);
    let input = source(yuv);
    let mut tiles = Vec::new();
    let mut grid = null_mut();
    // SAFETY: the vector of owned tiles lives through both encoding methods,
    // and each extraction requests a full padded 128-by-128 square.
    unsafe {
        if format != heif_compression_uncompressed {
            check(heif_encoder_set_lossy_quality(enc.0, 90));
        }
        for row in 0..4 {
            for col in 0..4 {
                let mut out = null_mut();
                check(heif_image_extract_area(
                    input.0,
                    col * 128,
                    row * 128,
                    128,
                    128,
                    null(),
                    &mut out,
                ));
                assert!(!out.is_null());
                tiles.push(Image(out));
            }
        }
        if incremental {
            check(heif_context_add_grid_image(
                c.0,
                512,
                512,
                4,
                4,
                null(),
                &mut grid,
            ));
            for (idx, tile) in tiles.iter().enumerate() {
                check(heif_context_add_image_tile(
                    c.0,
                    grid,
                    idx as u32 % 4,
                    idx as u32 / 4,
                    tile.0,
                    enc.0,
                ));
            }
        } else {
            let mut pointers = tiles.iter().map(|tile| tile.0).collect::<Vec<_>>();
            check(heif_context_encode_grid(
                c.0,
                pointers.as_mut_ptr(),
                4,
                4,
                enc.0,
                null(),
                &mut grid,
            ));
        }
    }
    assert!(!grid.is_null());
    drop(Handle(grid));
    let r = c.write();
    let h = r.primary();
    assert_eq!(h.size(), (512, 512));
    let positions = [
        (10, 10),
        (200, 200),
        (448, 100),
        (448, 200),
        (100, 458),
        (200, 458),
        (448, 458),
    ];
    if yuv {
        let img = h.decode(YUV, None, None).unwrap();
        let l = img.plane(heif_channel_Y, 512, 512, 1);
        let u = img.plane(heif_channel_Cb, 256, 256, 1);
        let v = img.plane(heif_channel_Cr, 256, 256, 1);
        for (x, y) in positions {
            let j = y / 2 * 256 + x / 2;
            assert_eq!([l[512 * y + x], u[j], v[j]], [gradient(x, y)[0], 80, 200]);
        }
    } else {
        let rgb = h
            .decode(RGB, None, None)
            .unwrap()
            .plane(heif_channel_interleaved, 512, 512, 3);
        let tolerance = if format == heif_compression_uncompressed {
            0
        } else {
            15
        };
        for (x, y) in positions {
            for (k, v) in gradient(x, y).into_iter().enumerate() {
                assert!(rgb[(y * 512 + x) * 3 + k].abs_diff(v) <= tolerance);
            }
        }
    }
}
#[test]
fn encode_grid_237_rgb() {
    grid(heif_compression_uncompressed, false, false)
}
#[test]
fn encode_grid_249_hevc() {
    grid(heif_compression_HEVC, false, false)
}
#[test]
fn encode_grid_260_av1() {
    grid(heif_compression_AV1, false, false)
}
#[test]
fn encode_grid_324_yuv() {
    grid(heif_compression_uncompressed, true, false)
}
#[test]
fn encode_grid_380_edge_padding() {
    grid(heif_compression_uncompressed, true, true)
}

fn solid(
    side: i32,
    layout: (heif_colorspace, heif_chroma),
    bits: i32,
    channels: &[u32],
    value: u16,
) -> Image {
    let mut i = Image::new(side, side, layout);
    for &ch in channels {
        let n = if layout == YUV && ch != heif_channel_Y {
            side / 2
        } else {
            side
        };
        i.add(ch, n, n, bits, |_, _| value);
    }
    i
}
#[test]
fn encode_handle_queries_86_written_image() {
    let mut count = 0;
    for fmt in [
        heif_compression_HEVC,
        heif_compression_AVC,
        heif_compression_JPEG,
        heif_compression_AV1,
        heif_compression_VVC,
        heif_compression_JPEG2000,
        heif_compression_uncompressed,
        heif_compression_HTJ2K,
    ] {
        // SAFETY: descriptor availability query only.
        if unsafe { heif_have_encoder_for_format(fmt) } == 0 {
            continue;
        }
        let c = Context::new();
        let i = solid(64, PLANAR, 8, &CHANNELS, 64);
        let enc = c.encoder(fmt);
        let mut out = null_mut();
        // SAFETY: queries only on a successfully encoded, live handle.
        unsafe {
            let e = heif_context_encode_image(c.0, i.0, enc.0, null(), &mut out);
            if e.code != 0 {
                assert!(out.is_null());
                continue;
            }
            assert!(!out.is_null());
            let h = Handle(out);
            count += 1;
            assert_eq!(h.size(), (64, 64));
            assert_eq!(heif_image_handle_get_luma_bits_per_pixel(h.0), -1);
            assert_eq!(heif_image_handle_get_chroma_bits_per_pixel(h.0), -1);
            let (mut space, mut chroma) = (0, 0);
            assert_ne!(
                heif_image_handle_get_preferred_decoding_colorspace(h.0, &mut space, &mut chroma)
                    .code,
                0
            );
            assert_eq!(heif_image_handle_has_alpha_channel(h.0), 0);
            for pos in [None, Some((0, 0))] {
                let decoded = h.decode(NATIVE, pos, None);
                if fmt != heif_compression_uncompressed {
                    assert!(decoded.is_err());
                }
            }
            let primary = c.primary();
            assert_eq!(heif_image_handle_get_luma_bits_per_pixel(primary.0), -1);
            assert_eq!(heif_image_handle_has_alpha_channel(primary.0), 0);
        }
    }
    assert!(count >= 3);
}
fn admit(img: Image, sequence: bool) -> (u32, u32, String) {
    let c = Context::new();
    let enc = c.encoder(heif_compression_HEVC);
    // SAFETY: owned encoder and input. Consume the message while both live.
    unsafe {
        let e = if sequence {
            let t = c.video(64, 64);
            heif_image_set_duration(img.0, 1);
            let e = heif_track_encode_sequence_image(t.0, img.0, enc.0, null());
            return (e.code, e.subcode, message(e));
        } else {
            heif_context_encode_image(c.0, img.0, enc.0, null(), null_mut())
        };
        (e.code, e.subcode, message(e))
    }
}
const YCC: [u32; 3] = [heif_channel_Y, heif_channel_Cb, heif_channel_Cr];
#[test]
fn encode_hevc_bitdepth_148_range() {
    assert_eq!(admit(Image::yuv(64, 64, 8), false).0, 0);
    detail(154, "control");
    for (line, layout, channels, seq) in [
        (162, YUV, &YCC[..], false),
        (168, MONO, &YCC[..1], false),
        (174, PLANAR, &CHANNELS[..], false),
        (180, YUV, &YCC[..], true),
    ] {
        let (code, sub, msg) = admit(solid(64, layout, 16, channels, 128), seq);
        assert_eq!(
            (code, sub),
            (
                heif_error_Unsupported_feature,
                heif_suberror_Unsupported_bit_depth
            )
        );
        assert!(msg.contains("hvcC"));
        detail(line, "16-bit");
    }
}
#[test]
fn encode_plane_layout_119_channels() {
    assert_eq!(admit(solid(32, PLANAR, 8, &CHANNELS, 128), false).0, 0);
    detail(126, "control");
    let [r, g, b] = CHANNELS;
    for (line, layout, channels) in [
        (137, PLANAR, &CHANNELS[..2]),
        (144, YUV, &YCC[..2]),
        (151, PLANAR, &[r, g, b, heif_channel_depth]),
        (159, MONO, &YCC[..2]),
        (166, PLANAR, &[r, r, g, b]),
    ] {
        assert_eq!(
            admit(solid(32, layout, 8, channels, 128), false).0,
            heif_error_Usage_error
        );
        detail(line, "reject");
    }
    let i = solid(32, PLANAR, 8, &CHANNELS, 128);
    let mut id = 0;
    // SAFETY: writable ID slot, matching dimensions.
    check(unsafe {
        heif_image_add_component(
            i.0,
            32,
            32,
            heif_cmpd_component_type_padded as u16,
            heif_component_datatype_unsigned_integer,
            8,
            &mut id,
        )
    });
    assert_eq!(admit(i, false).0, 0);
    detail(176, "accept");
}
#[test]
fn encode_plane_layout_200_depth() {
    for (layout, channels) in [(MONO, &YCC[..1]), (YUV, &YCC[..]), (PLANAR, &CHANNELS[..])] {
        for bits in [10, 12] {
            for over in [false, true] {
                let value = (1 << bits) - 1 + u16::from(over);
                let (code, _, msg) = admit(solid(32, layout, bits, channels, value), false);
                assert_eq!(msg.contains("exceed its bit depth"), over);
                if over {
                    assert_eq!(code, heif_error_Usage_error);
                }
            }
        }
    }
}
