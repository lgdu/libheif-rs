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
