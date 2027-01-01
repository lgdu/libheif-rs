// SPDX-License-Identifier: LGPL-3.0-or-later
#![cfg(feature = "openjph")]
use heif_j2k::{Format::*, *};
use heif_pixels::ENCODE_COLOR;

fn pixels(f: Format, image: (u32, u32), tile: (u32, u32)) -> GridComponents {
    let mut data = GridComponents {
        grid: ReferenceGrid { image, tile },
        width: 201,
        height: 167,
        format: f,
        source_color: ENCODE_COLOR,
        bytes: vec![],
    };
    let unit = f.bytes_per_sample();
    let n = data.required_bytes().unwrap() / unit;
    for i in 0..n {
        let s = (i * 41 + i / 31 * 23 + i / 57 * 29 + 13) as u16 & ((1 << f.bit_depth()) - 1);
        data.bytes.extend_from_slice(&s.to_le_bytes()[..unit]);
    }
    data
}
fn settings() -> HtOptions<'static> {
    HtOptions {
        lossless: true,
        decompositions: 3,
        tile: Some((96, 72)),
        ..Default::default()
    }
}
#[test]
fn offset_partial_tiles_at_each_resolution() {
    for f in [I400, I420, I422p10, I444p12] {
        for origin in [(16, 12), (13, 9)] {
            let p = pixels(f, origin, (4, 3));
            let file = p.encode_ht(settings()).unwrap();
            let limits = DecodeLimits {
                max_tiles: 9,
                max_tile_header_bytes: 9 * (8192 + 1088 * f.plane_count() as u64),
            };
            for discard in 0..=3 {
                let decoded = decode_resolution(&file, discard, limits)
                    .unwrap_or_else(|e| panic!("{f:?} {origin:?} {discard} {e}"));
                assert_eq!(decoded.format, f);
                assert_eq!(decoded.bytes.len(), decoded.required_bytes().unwrap());
                let scale = 1 << discard;
                assert_eq!(
                    decoded.width,
                    (p.width + origin.0).div_ceil(scale) - origin.0.div_ceil(scale)
                );
                if discard == 0 {
                    assert_eq!(p.bytes, decoded.bytes);
                    if origin.0 % 2 == 0 || f.chroma_divisor() == 1 {
                        assert_eq!(p.bytes, decode_planar(&file).unwrap().bytes);
                    } else {
                        assert!(decode_planar(&file).is_err());
                    }
                }
            }
            assert!(decode_resolution(&file, 4, limits).is_err());
            assert!(
                decode_resolution(
                    &file,
                    1,
                    DecodeLimits {
                        max_tiles: 8,
                        ..limits
                    }
                )
                .is_err()
            );
            assert!(
                decode_resolution(
                    &file,
                    1,
                    DecodeLimits {
                        max_tile_header_bytes: limits.max_tile_header_bytes - 1,
                        ..limits
                    }
                )
                .is_err()
            );
        }
    }
}
#[test]
fn validate_phased_input_before_encoding() {
    let mut p = pixels(I420p10, (13, 9), (4, 3));
    assert_eq!(p.component(1).unwrap().width, 100);
    assert!(p.component(3).is_err());
    p.bytes[1] = 255;
    assert!(p.encode_ht(settings()).is_err());
    p.bytes[1] = 0;
    p.grid.tile = (14, 9);
    assert!(p.encode_ht(settings()).is_err());
    p.grid.tile = (0, 0);
    p.grid.image = (96, 9);
    p.width -= 1;
    p.bytes.truncate(p.required_bytes().unwrap());
    assert!(p.encode_ht(settings()).is_err());
    p.bytes.pop();
    assert!(p.encode_ht(settings()).is_err());
}

#[test]
fn quality_prefix_and_resolution_are_independent() {
    let settings = HtOptions {
        progression: Progression::Rlcp,
        tile_parts: TileParts::Resolution,
        tlm: true,
        ..settings()
    };
    for f in [I400, I400p12, I420, I420p10, I420p12, I422p10, I444p12] {
        for (image, tile) in [((0, 0), (0, 0)), ((16, 12), (4, 3)), ((13, 9), (4, 3))] {
            let p = pixels(f, image, tile);
            let file = p.encode_ht_layers(settings, &[0, 0, 1, 2]).unwrap();
            let info =
                Codestream::parse(&heif_core::PrimaryItem::parse(&file).unwrap().data).unwrap();
            assert_eq!((info.quality_layers, info.levels), (3, 3));
            let limits = DecodeLimits::default();
            for d in 0..=3 {
                let all = decode_resolution(&file, d, limits).unwrap();
                if d == 0 {
                    assert_eq!(all.bytes, p.bytes)
                }
                for n in 1..=3 {
                    let preview = decode_resolution_layers(&file, d, n, limits).unwrap();
                    assert_eq!((preview.width, preview.height), (all.width, all.height));
                    assert_eq!(
                        preview.bytes == all.bytes,
                        n + u16::from(d) >= 3,
                        "{f:?} {image:?} L{n} R{d}"
                    );
                }
            }
            assert!(
                decode_resolution_layers(
                    &file,
                    3,
                    1,
                    DecodeLimits {
                        max_tiles: 8,
                        ..limits
                    }
                )
                .is_err()
            );
        }
    }
}

#[test]
fn empty_packets_and_nonstandard_code_blocks() {
    let mut p = pixels(I420p10, (13, 9), (4, 3));
    let mut config = HtOptions {
        progression: Progression::Rlcp,
        tile_parts: TileParts::Resolution,
        block: (16, 8),
        ..settings()
    };
    for lossless in [false, true] {
        config.lossless = lossless;
        let original = p.encode_ht(config).unwrap();
        let layers = p.encode_ht_layers(config, &[0, 1, 2, 3]).unwrap();
        for d in 0..=3 {
            let full = decode_resolution(&original, d, DecodeLimits::default()).unwrap();
            let limited =
                decode_resolution_layers(&layers, d, 4 - d as u16, DecodeLimits::default())
                    .unwrap();
            assert!(limited.bytes == full.bytes);
        }
    }
    assert_eq!(
        p.encode_ht_layers_packet(config, &[0, 0, 0, 0]).unwrap(),
        p.encode_ht_packet(config).unwrap()
    );
    for bad in [
        &[][..],
        &[0, 0],
        &[1, 1, 1, 1],
        &[0, 0, 2, 2],
        &[0, 1, 0, 1],
    ] {
        assert!(p.encode_ht_layers_packet(config, bad).is_err());
    }
    assert!(
        p.encode_ht_layers_packet(settings(), &[0, 0, 1, 2])
            .is_err()
    );
    p.bytes
        .chunks_exact_mut(2)
        .for_each(|v| v.copy_from_slice(&512u16.to_le_bytes()));
    let file = p.encode_ht_layers(config, &[0, 1, 1, 1]).unwrap();
    assert_eq!(
        decode_resolution_layers(&file, 0, 1, DecodeLimits::default())
            .unwrap()
            .bytes,
        p.bytes
    );
}

#[test]
fn short_final_tile_reaches_each_resolution_boundary() {
    let options = HtOptions {
        progression: Progression::Rlcp,
        tile_parts: TileParts::Resolution,
        comment: Some("separate quality prefixes"),
        ..settings()
    };
    for f in [I400, I420, I422p10, I444p12] {
        let mut p = pixels(f, (13, 9), (4, 3));
        for (w, h) in [(184, 139), (185, 140), (189, 144)] {
            p.width = w;
            p.height = h;
            p.bytes.resize(p.required_bytes().unwrap(), 0);
            let file = p.encode_ht_layers(options, &[0, 1, 1, 2]).unwrap();
            for d in 0..=3 {
                let expected =
                    decode_resolution(&p.encode_ht(options).unwrap(), d, DecodeLimits::default())
                        .unwrap();
                let actual = decode_resolution_layers(
                    &file,
                    d,
                    [3, 2, 2, 1][d as usize],
                    DecodeLimits::default(),
                )
                .unwrap();
                assert!(actual.bytes == expected.bytes, "{f:?} {w}x{h}, {d}");
            }
        }
    }
}

#[test]
fn even_dimensions_cannot_hide_a_nonzero_chroma_phase() {
    for (f, origin, phased) in [
        (I420, (13, 8), true),
        (I420p10, (12, 9), true),
        (I422p12, (13, 9), true),
        (I422p12, (12, 9), false),
        (I444, (13, 9), false),
    ] {
        let mut p = pixels(f, origin, (3, 3));
        p.width = 200;
        p.height = 166;
        p.bytes.truncate(p.required_bytes().unwrap());
        let file = p.encode_ht(settings()).unwrap();
        let dense = decode_planar(&file);
        let limits = DecodeLimits::default();
        let native = decode_native_with_backend(&file, DecoderBackend::OpenJpeg, limits);
        if phased {
            assert!(matches!(
                dense,
                Err(Error::Container(heif_core::ItemError::Unsupported(_)))
            ));
            assert!(matches!(
                native,
                Err(Error::Container(heif_core::ItemError::Unsupported(_)))
            ));
        } else {
            assert_eq!(dense.unwrap().bytes, p.bytes);
            assert_eq!(native.unwrap().planes.concat(), p.bytes);
        }
        let actual = decode_resolution(&file, 0, limits).unwrap();
        assert_eq!(actual.grid, p.grid);
        assert_eq!(actual.component(1).unwrap(), p.component(1).unwrap());
        assert_eq!(actual.bytes, p.bytes);
    }
}
