// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;
use crate::{EncodeMode, Format, encode_planar};
use heif_core::{
    GridTransform::{Crop, Rotate},
    OverlayInput, mux_overlay,
};

fn mono(w: u32, h: u32, depth: u8, sample: impl Fn(u32) -> u16) -> Vec<u8> {
    let format = match depth {
        8 => Format::I400,
        10 => Format::I400p10,
        12 => Format::I400p12,
        _ => unreachable!(),
    };
    let bytes = (0..w * h)
        .flat_map(|i| {
            sample(i)
                .to_le_bytes()
                .into_iter()
                .take(format.bytes_per_sample())
        })
        .collect();
    encode_planar(
        &PlanarImage {
            width: w,
            height: h,
            format,
            source_color: heif_pixels::ENCODE_COLOR,
            bytes,
        },
        EncodeMode::Lossless,
    )
    .unwrap()
}

// Positions from libheif v1.23.7 tests/overlay_offsets.cc. Use actual AV1
// and HEVC data and a pixel-by-pixel oracle independent of the clip logic.
#[test]
fn offsets_and_repeated_ids_in_both_field_sizes() {
    let file = mono(8, 8, 8, |i| (i + 1) as u16);
    let src = OverlayInput {
        color: &file,
        alpha: None,
        premultiplied: false,
    };
    let cases: &[(u32, &[(i32, i32)])] = &[
        (8, &[(-4, -4)]),
        (8, &[(-6, -2)]),
        (8, &[(0, -5)]),
        (8, &[(-2, -3)]),
        (8, &[(-1, 0)]),
        (8, &[(5, 6)]),
        (8, &[(7, 7)]),
        (8, &[(-8, 0)]),
        (8, &[(0, 8)]),
        (4, &[(-8, -8)]),
        (4, &[(4, 0)]),
        (4, &[(0, 0)]),
        (4, &[(-2, -2)]),
        (4, &[(-4, -4)]),
        (8, &[(0, 0), (-4, -4)]),
        (4, &[(0, 0), (-4, -4)]),
        (8, &[(-4, -4), (0, 0)]),
        (8, &[(0, 0), (2, 2), (-6, -6)]),
    ];
    for &(size, placements) in cases {
        let mut expected = [12, 100, 253].repeat((size * size) as usize);
        for &(x, y) in placements {
            for j in 0..8 {
                for i in 0..8 {
                    let (a, b) = ((i + x) as u32, (j + y) as u32);
                    if a < size && b < size {
                        let pos = ((b * size + a) * 3) as usize;
                        expected[pos..pos + 3].fill((j * 8 + i + 1) as u8);
                    }
                }
            }
        }
        for wide in [false, true] {
            let mut layers = placements
                .iter()
                .map(|&(x, y)| OverlayLayer { id: 2, x, y })
                .collect::<Vec<_>>();
            if wide {
                layers.push(OverlayLayer {
                    id: 2,
                    x: i32::MIN,
                    y: i32::MAX,
                });
            }
            let overlay = mux_overlay(
                (size, size),
                [0xcab, 0x64cc, 0xfdfe, 0],
                &[src],
                &layers,
                &[],
            )
            .unwrap();
            let d = OverlayDecoder::new(&overlay, true).unwrap();
            assert_eq!(d.image.item.data[1], u8::from(wide));
            assert_eq!(d.layers(), layers);
            assert_eq!(crate::decode(&overlay).unwrap().rgb, expected);
        }
    }
}

#[test]
fn transparent_background_and_premultiplication_are_explicit() {
    let alpha = mono(64, 64, 8, |_| 128);
    for premultiplied in [true, false] {
        let value = if premultiplied { 64 } else { 128 };
        let color = mono(64, 64, 8, |_| value);
        let src = OverlayInput {
            color: &color,
            alpha: Some(&alpha),
            premultiplied,
        };
        let bg = [0xffff, 0, 0, 0];
        let data = mux_overlay(
            (66, 64),
            bg,
            &[src],
            &[OverlayLayer { id: 2, x: 1, y: 0 }],
            &[
                Crop {
                    left: 0,
                    top: 0,
                    width: 65,
                    height: 64,
                },
                Rotate(1),
            ],
        )
        .unwrap();
        let d = OverlayDecoder::for_item(&data, 1, true).unwrap();
        assert_eq!(d.background(), bg);
        assert_eq!(d.dimensions(), (64, 65));
        assert_eq!(
            OverlayDecoder::new(&data, false).unwrap().dimensions(),
            (66, 64)
        );
        assert!(OverlayDecoder::for_item(&data, 2, true).is_err());
        assert!(d.decode_planar_with_threads(0).is_err());
        assert!(d.decode_planar_with_threads(65).is_err());
        let straight = d.decode_rgba(CompositeMode::SourceOver).unwrap();
        assert!(!straight.premultiplied);
        assert_eq!(&straight.rgba[..4], &[128, 128, 128, 128]);
        assert_eq!(&straight.rgba[64 * 64 * 4..][..4], &[255, 0, 0, 0]);
        let a = d.compose(4).unwrap();
        assert_eq!(a.alpha.len(), 64 * 65);
        assert_eq!((a.alpha[0], a.alpha[64 * 64]), (128, 0));
        let reference = d.decode_rgba(CompositeMode::Libheif).unwrap();
        let low = (value * 128 / 255) as u8;
        assert_eq!(&reference.rgba[..4], &[127 + low, low, low, 255]);
        assert_eq!(
            crate::decode_item_rgba(&data, 1).unwrap().rgba,
            reference.rgba
        );
        assert_eq!(
            crate::decode_item(&data, 1).unwrap().rgb,
            d.decode_rgb().unwrap().rgb
        );
        let native = crate::decode_planar(&data).unwrap();
        assert_eq!(native.format, Format::I444);
        assert_eq!(native.source_color.matrix, 0);
        assert_eq!(native.bytes, d.decode_planar().unwrap().bytes);
        let mut reuse = vec![0; native.bytes.len()];
        crate::decode_planar_into(&data, &mut reuse).unwrap();
        assert_eq!(reuse, native.bytes);
        assert_eq!(
            crate::with_decoded_planes(&data, |v| v.to_planar().unwrap().bytes).unwrap(),
            native.bytes
        );
    }
}

#[test]
fn wide_alpha_byte_order_and_opaque_defaults() {
    let color = mono(64, 64, 12, |_| 2991);
    let alpha = mono(64, 64, 10, |_| 341);
    let src = OverlayInput {
        color: &color,
        alpha: Some(&alpha),
        premultiplied: false,
    };
    let data = mux_overlay(
        (64, 64),
        [0; 4],
        &[src],
        &[OverlayLayer { id: 2, x: 0, y: 0 }],
        &[],
    )
    .unwrap();
    let d = OverlayDecoder::new(&data, true).unwrap();
    assert!(d.decode_rgba(CompositeMode::SourceOver).is_err());
    for fmt in [WideFormat::RgbaLe, WideFormat::RgbaBe] {
        let word = if fmt == WideFormat::RgbaLe {
            u16::to_le_bytes
        } else {
            u16::to_be_bytes
        };
        let straight = d.decode_wide_rgba(fmt, CompositeMode::SourceOver).unwrap();
        assert_eq!(straight.bit_depth, 12);
        assert_eq!(
            &straight.bytes[..8],
            [2991, 2991, 2991, 1365].map(word).as_flattened()
        );
        let (opaque, prem) = crate::decode_wide_rgba(&data, fmt).unwrap();
        assert!(!prem);
        assert_eq!(
            &opaque.bytes[..8],
            [997, 997, 997, 4095].map(word).as_flattened()
        );
        assert_eq!(
            opaque.bytes,
            d.decode_wide_rgba(fmt, CompositeMode::Libheif)
                .unwrap()
                .bytes
        );
    }
}

// As in libheif's overlay_amplification.cc, a shallow canvas containing
// another canvas decodes normally. Use a genuine HEVC or AV1 colour leaf.
#[test]
fn shallow_overlay_with_one_input_per_canvas() {
    use heif_core::{
        OverlayItem::{Canvas, Coded},
        mux_overlay_graph,
    };
    let tile = mono(8, 8, 8, |_| 127);
    let data = mux_overlay_graph(&[
        Canvas {
            size: (8, 8),
            background: [0; 4],
            layers: &[OverlayLayer { id: 2, x: 0, y: 0 }],
            transforms: &[],
        },
        Canvas {
            size: (8, 8),
            background: [0; 4],
            layers: &[OverlayLayer { id: 3, x: 0, y: 0 }],
            transforms: &[],
        },
        Coded(OverlayInput {
            color: &tile,
            alpha: None,
            premultiplied: false,
        }),
    ])
    .unwrap();
    assert_eq!(crate::decode(&data).unwrap().rgb, [127; 8 * 8 * 3]);
}

#[test]
fn nested_coverage_is_straight_and_transformed_before_reuse() {
    use heif_core::{
        OverlayItem::{Canvas, Coded},
        mux_overlay_graph,
    };
    for depth in [8, 10, 12] {
        let max = (1u16 << depth) - 1;
        let a = max.div_ceil(2);
        let sample = mono(64, 64, depth, |_| a);
        let data = mux_overlay_graph(&[
            Canvas {
                size: (132, 70),
                background: [0, 65535, 0, 0],
                layers: &[OverlayLayer { id: 2, x: 1, y: 1 }],
                transforms: &[],
            },
            Canvas {
                size: (130, 68),
                background: [0, 0, 65535, 0],
                layers: &[
                    OverlayLayer { id: 3, x: 0, y: 0 },
                    OverlayLayer { id: 3, x: 65, y: 0 },
                ],
                transforms: &[],
            },
            Canvas {
                size: (66, 64),
                background: [65535, 0, 0, 0],
                layers: &[OverlayLayer { id: 4, x: 1, y: 0 }],
                transforms: &[Rotate(1)],
            },
            Coded(OverlayInput {
                color: &sample,
                alpha: Some(&sample),
                premultiplied: true,
            }),
        ])
        .unwrap();
        let d = OverlayDecoder::new(&data, true).unwrap();
        assert!(OverlayDecoder::for_item(&data, 2, true).is_err());
        let pixel = |image: &WideImage, x: usize, y: usize| -> [u16; 4] {
            let first = (y * 132 + x) * 8;
            std::array::from_fn(|i| {
                let pos = first + i * 2;
                u16::from_le_bytes([image.bytes[pos], image.bytes[pos + 1]])
                    >> (image.bit_depth - depth)
            })
        };
        let straight = d
            .decode_wide_rgba(WideFormat::RgbaLe, CompositeMode::SourceOver)
            .unwrap();
        let opaque = d.decode_wide_with_threads(WideFormat::RgbaLe, 4).unwrap();
        assert_eq!(
            crate::decode_wide(&data, WideFormat::RgbaLe).unwrap().bytes,
            opaque.bytes
        );
        let low = (u32::from(a).pow(2) / u32::from(max)) as u16;
        for x in [1, 66] {
            assert_eq!(pixel(&straight, x, 1), [0, max, 0, 0]);
            assert_eq!(pixel(&straight, x, 2), [max, max, max, a]);
            assert_eq!(pixel(&opaque, x, 1), [max, 0, 0, max]);
            assert_eq!(pixel(&opaque, x, 2), [max - a + low, low, low, max]);
        }
        assert_eq!(pixel(&opaque, 65, 2), [0, 0, max, max]);
        let raw = OverlayDecoder::new(&data, false)
            .unwrap()
            .decode_wide(WideFormat::RgbaLe)
            .unwrap();
        assert_eq!(pixel(&raw, 1, 2), [max, 0, 0, max]);
        assert_eq!(pixel(&raw, 2, 1), [max - a + low, low, low, max]);
        let composed = d.compose(1).unwrap();
        let multi = d.compose(4).unwrap();
        assert_eq!(composed.alpha, multi.alpha);
        assert_eq!(composed.color.bytes, multi.color.bytes);
    }
}

#[test]
fn p192_derived_mask_applies_once_per_placement() {
    use heif_core::{
        DerivedItem::{Coded, Grid, Identity},
        OverlayItem::{Canvas, Derived},
        mux_overlay_graph_with_alpha,
    };

    let layers = [
        OverlayLayer {
            id: 2,
            x: -7,
            y: -3,
        },
        OverlayLayer {
            id: 2,
            x: 56,
            y: 28,
        },
    ];
    let canvas = Canvas {
        size: (157, 82),
        background: [0; 4],
        layers: &layers,
        transforms: &[],
    };
    let crop = [Crop {
        left: 3,
        top: 1,
        width: 120,
        height: 60,
    }];
    let opacity = |i: u32| (i * 17 % 256) as u16;
    let tile_index = |i: u32| (i / 120 + 1) * 64 + (i % 120 + 3) % 64;
    let alpha = mono(64, 64, 8, opacity);
    let flat_alpha = mono(120, 60, 8, |i| opacity(tile_index(i)));
    let mask = [
        Grid {
            size: (128, 64),
            inputs: &[2, 2],
            transforms: &crop,
        },
        Identity {
            input: 3,
            transforms: &[],
        },
        Coded(&alpha),
    ];
    for premultiplied in [false, true] {
        let luma = |i| if premultiplied { opacity(i) / 2 } else { 128 };
        let color = mono(64, 64, 8, luma);
        let flat_color = mono(120, 60, 8, |i| luma(tile_index(i)));
        let graph = [
            Identity {
                input: 2,
                transforms: &crop,
            },
            Grid {
                size: (128, 64),
                inputs: &[3, 3],
                transforms: &[],
            },
            Coded(&color),
        ];
        let items = [canvas, Derived(&graph)];
        let pair = (2, &mask[..], premultiplied);
        let file = mux_overlay_graph_with_alpha(&items, &[pair]).unwrap();
        let flat = mux_overlay(
            (157, 82),
            [0; 4],
            &[OverlayInput {
                color: &flat_color,
                alpha: Some(&flat_alpha),
                premultiplied,
            }],
            &layers,
            &[],
        )
        .unwrap();
        let decoder = OverlayDecoder::new(&file, true).unwrap();
        let expected = OverlayDecoder::new(&flat, true)
            .unwrap()
            .compose(1)
            .unwrap();
        for threads in [1, 4] {
            let actual = decoder.compose(threads).unwrap();
            assert!(actual.alpha == expected.alpha);
            assert!(actual.color.bytes == expected.color.bytes);
        }
        assert!(mux_overlay_graph_with_alpha(&items, &[pair, pair]).is_err());
        assert!(mux_overlay_graph_with_alpha(&items, &[(1, &mask, true)]).is_err());
        assert!(mux_overlay_graph_with_alpha(&items, &[(2, &[Coded(&alpha)], true)]).is_err());
        if let Some(path) = std::env::var_os("HEIF_P19_GRID_OUTPUT") {
            let ext = if cfg!(heif_av1) { "avif" } else { "heic" };
            let root = std::path::Path::new(&path);
            std::fs::write(root.join(format!("overlay-{premultiplied}.{ext}")), file).unwrap();
            std::fs::write(root.join(format!("flat-{premultiplied}.{ext}")), flat).unwrap();
        }
    }
    // Each 16x16 grid is legal, but twice placing a pair expands to over
    // 1,000 item visits, even when most of the overlay lies off canvas.
    let many = [
        Grid {
            size: (1024, 1024),
            inputs: &[2; 256],
            transforms: &[],
        },
        Coded(&alpha),
    ];
    assert!(mux_overlay_graph_with_alpha(&[canvas, Derived(&many)], &[]).is_ok());
    assert!(mux_overlay_graph_with_alpha(&[canvas, Derived(&many)], &[(2, &many, false)]).is_err());
}
