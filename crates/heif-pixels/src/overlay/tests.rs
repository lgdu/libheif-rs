// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;

const GBR: Nclx = Nclx {
    primaries: 1,
    transfer: 13,
    matrix: 0,
    full_range: true,
};

// Geometry and 8-bit patterns from libheif 1.23.7 tests/pixelimage_overlay.cc.
// Check the entire canvas using the inverse mapping for each destination.
#[test]
fn inside_partial_and_invisible_placements() {
    let offsets = [
        (2, 3),
        (0, 0),
        (-1, -1),
        (-3, -2),
        (-4, 0),
        (0, -3),
        (-4, 3),
        (3, -3),
        (6, 5),
        (7, 7),
        (-2, 6),
        (5, -1),
        (-5, 0),
        (0, -4),
        (8, 0),
        (0, 8),
        (-5, -4),
        (8, 8),
        (i32::MIN, 0),
        (0, i32::MIN),
        (i32::MIN, i32::MIN),
        (i32::MAX, 0),
        (0, i32::MAX),
        (i32::MAX, i32::MAX),
    ];
    for (color, mask) in [
        (Format::I444, Format::I400),
        (Format::I444p10, Format::I400p10),
        (Format::I444p12, Format::I400p12),
    ] {
        let shift = color.bit_depth() - 8;
        let max = (1u32 << color.bit_depth()) - 1;
        let mut src = filled((5, 4), color, GBR, &[0; 3]).unwrap();
        let mut alpha = filled((5, 4), mask, GBR, &[0]).unwrap();
        for y in 0..4 {
            for x in 0..5 {
                let v = (16 * y + x) as u16;
                let i = y * 5 + x;
                for (c, val) in [200 - v, 128 + v, 1 + v].into_iter().enumerate() {
                    put(&mut src, 20 * c + i, (val << shift) + ((1 << shift) - 1));
                }
                put(
                    &mut alpha,
                    i,
                    [0, max as u16, (max / 2 + 1) as u16][(x + y) % 3],
                );
            }
        }
        for (dx, dy) in offsets {
            for mask in [None, Some(&alpha)] {
                let mut canvas = OverlayCanvas::new(
                    (8, 8),
                    [100 << 8; 4],
                    color.bit_depth(),
                    GBR,
                    CompositeMode::Libheif,
                )
                .unwrap();
                canvas.place(&src, mask, false, (dx, dy)).unwrap();
                let (output, coverage) = canvas.finish();
                assert!(coverage.is_none());
                for y in 0..8i64 {
                    for x in 0..8i64 {
                        let (u, v) = (x - i64::from(dx), y - i64::from(dy));
                        let bg = 100u32 << shift;
                        for c in 0..3 {
                            let expected = if (0..5).contains(&u) && (0..4).contains(&v) {
                                let i = (5 * v + u) as usize;
                                let a = mask.map_or(max, |m| u32::from(get(m, i)));
                                let s = u32::from(get(&src, c * 20 + i));
                                (s * a + bg * (max - a)) / max
                            } else {
                                bg
                            };
                            assert_eq!(
                                get(&output, c * 64 + (8 * y + x) as usize),
                                expected as u16
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn source_over_keeps_native_mask_precision_and_normalizes_straight_codes() {
    let mut mask = filled((1, 1), Format::I400p12, GBR, &[0]).unwrap();
    for prem in [false, true] {
        for byte in [0u8, 1, 63, 127, 255] {
            let bg = [0x6400, 0x6400, 0x6400, u16::from(byte) << 8];
            for code in [0, 1, 15, 16, 63, 1001, 2048, 3007, 4095] {
                let a = f64::from(code) / 4095.;
                let d = f64::from(byte) / 255.;
                let opacity = a + d * (1. - a);
                let input = if prem { (193. * a).round() as u16 } else { 193 };
                let src = filled((1, 1), Format::I444, GBR, &[input << 8; 3]).unwrap();
                put(&mut mask, 0, code);
                let mut canvas =
                    OverlayCanvas::new((1, 1), bg, 8, GBR, CompositeMode::SourceOver).unwrap();
                canvas.place(&src, Some(&mask), prem, (0, 0)).unwrap();
                let (result, alpha) = canvas.finish();
                let fg = if prem {
                    f64::from(input).min(255. * a)
                } else {
                    193. * a
                };
                let expected = if a == 0. {
                    100
                } else {
                    ((fg + 100. * d * (1. - a)) / opacity).round() as u8
                };
                assert_eq!(result.bytes, [expected; 3]);
                assert_eq!(alpha.unwrap().bytes, [(255. * opacity).round() as u8]);
            }
        }
    }
}

#[test]
fn reject_mismatched_or_invalid_planes_before_writing() {
    let mut dst = OverlayCanvas::new((4, 5), [0; 4], 10, GBR, CompositeMode::SourceOver).unwrap();
    let mut src = filled((2, 3), Format::I444p10, GBR, &[65535; 3]).unwrap();
    let mut mask = filled((2, 3), Format::I400p10, GBR, &[0]).unwrap();
    put(&mut mask, 0, 1024);
    assert!(dst.place(&src, Some(&mask), false, (0, 0)).is_err());
    mask.width = 1;
    assert!(dst.place(&src, Some(&mask), false, (0, 0)).is_err());
    src.bytes.pop();
    assert!(dst.place(&src, None, false, (0, 0)).is_err());
    let (rgb, alpha) = dst.finish();
    assert_eq!(rgb.bytes, [0; 120]);
    assert_eq!(alpha.unwrap().bytes, [0; 40]);
}

#[test]
fn mixed_depth_alpha_passes_through_source_depth_only_in_compatibility_mode() {
    // White 8-bit colour on an opaque black 10-bit canvas. Mask values
    // below 4 disappear when libheif converts the source to uniform 8-bit.
    let size = (4, 1);
    let src = filled(size, Format::I444, GBR, &[65535; 3]).unwrap();
    let mut mask = filled(size, Format::I400p10, GBR, &[0]).unwrap();
    for (i, code) in [3, 4, 512, 1023].into_iter().enumerate() {
        put(&mut mask, i, code);
    }
    for (mode, expected) in [
        (CompositeMode::Libheif, [0, 4, 514, 1023]),
        (CompositeMode::SourceOver, [3, 4, 512, 1023]),
    ] {
        let mut dst = OverlayCanvas::new(size, [0, 0, 0, 65535], 10, GBR, mode).unwrap();
        dst.place(&src, Some(&mask), false, (0, 0)).unwrap();
        let (color, _) = dst.finish();
        for i in 0..12 {
            assert_eq!(get(&color, i), expected[i % 4]);
        }
    }
}
