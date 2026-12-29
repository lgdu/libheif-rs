// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{Invalid, OverlayDecoder, OverlayLayer, Unsupported};
use crate::{EncodeMode, Format, HdrPrimaries, HdrRgbaImage, PlanarImage, encode_planar};
use heif_core::{
    GridTransform::{Crop, Mirror, Rotate},
    OverlayInput,
    OverlayItem::{Canvas, Coded, Derived},
    mux_overlay_graph,
};

fn encode(format: Format, side: u32, bytes: Vec<u8>) -> Vec<u8> {
    encode_planar(
        &PlanarImage {
            width: side,
            height: side,
            format,
            source_color: heif_pixels::ENCODE_COLOR,
            bytes,
        },
        EncodeMode::Lossless,
    )
    .unwrap()
}

// The encoder emits the canonical 1/13/6 planar colour profile. Relabel
// its lossless G, B, R test planes without changing the coded samples.
fn tag(file: &mut [u8], primaries: u8, transfer: u8, matrix: u8, full: bool) {
    let start = file.windows(4).position(|v| v == b"nclx").unwrap() + 4;
    file[start..start + 7].copy_from_slice(&[
        0,
        primaries,
        0,
        transfer,
        0,
        matrix,
        u8::from(full) << 7,
    ]);
}

fn layer(id: u32, x: i32, y: i32) -> OverlayLayer {
    OverlayLayer { id, x, y }
}

fn check(image: &HdrRgbaImage, x: u32, y: u32, expected: [f64; 4]) {
    let start = ((y * image.width + x) * 8) as usize;
    for (i, code) in expected.into_iter().enumerate() {
        let word = start + 2 * i;
        let got = u16::from_le_bytes(image.rgba16_le[word..word + 2].try_into().unwrap());
        let want = (code.clamp(0., 1.) * 65535.).round() as u16;
        assert!(
            got.abs_diff(want) <= 1,
            "({x},{y}) channel {i}: {got} != {want}"
        );
    }
}

#[test]
fn signed_light_survives_three_transformed_transparent_canvases() {
    let mask: Vec<u8> = (0..64).map(|i| [0, 1, 64, 128, 255][i % 5]).collect();
    // Red is associated in the encoded domain. The green layer underneath
    // uses straight colour and a 10-bit mask with exactly 2/3 coverage.
    // Explicit transparent padding keeps the raw (no clap) path identical
    // for HEVC encoders with a minimum coded width of 64 and for AV1.
    let mut red_codes = vec![0; 4096];
    let mut green_codes = vec![0; 8192];
    for (i, &a) in mask.iter().enumerate() {
        let pos = (i / 8) * 64 + i % 8;
        red_codes[pos] = a;
        green_codes[2 * pos..2 * pos + 2].copy_from_slice(&682u16.to_le_bytes());
    }
    let mut red = encode(
        Format::I444,
        64,
        [vec![0; 8192], red_codes.clone()].concat(),
    );
    let mut green = encode(Format::I444, 64, [vec![204; 4096], vec![0; 8192]].concat());
    tag(&mut red, 9, 13, 0, true);
    tag(&mut green, 12, 8, 0, true);
    let red_mask = encode(Format::I400, 64, red_codes);
    let green_mask = encode(Format::I400p10, 64, green_codes);
    let file = mux_overlay_graph(&[
        Canvas {
            size: (13, 12),
            background: [0, 0, 65535, 0],
            layers: &[layer(4, 2, 1), layer(2, 3, 1)],
            transforms: &[
                Mirror(0),
                Crop {
                    left: 1,
                    top: 2,
                    width: 11,
                    height: 9,
                },
                Rotate(1),
            ],
        },
        Canvas {
            size: (11, 10),
            background: [0, 65535, 0, 0],
            layers: &[layer(3, -2, 1), layer(3, 3, 0)],
            transforms: &[
                Crop {
                    left: 1,
                    top: 1,
                    width: 9,
                    height: 8,
                },
                Rotate(3),
            ],
        },
        Canvas {
            size: (10, 9),
            background: [65535, 0, 0, 0],
            layers: &[layer(5, 1, 0)],
            transforms: &[
                Rotate(1),
                Crop {
                    left: 1,
                    top: 1,
                    width: 7,
                    height: 8,
                },
                Mirror(1),
            ],
        },
        Coded(OverlayInput {
            color: &green,
            alpha: Some(&green_mask),
            premultiplied: false,
        }),
        Coded(OverlayInput {
            color: &red,
            alpha: Some(&red_mask),
            premultiplied: true,
        }),
    ])
    .unwrap();
    // Invert each of the three explicit layouts back to the coded mask.
    // The two placements can overlap. Collapse them analytically before
    // blending their BT.2020 red with Display P3 green in the target space.
    for process in [true, false] {
        let decoder = OverlayDecoder::new(&file, process).unwrap();
        let size = if process { (9, 11) } else { (13, 12) };
        assert_eq!(decoder.dimensions(), size);
        for (target, r, g) in [
            (
                HdrPrimaries::Srgb,
                [1.660491, -0.1245505, -0.0181508],
                [-0.2249402, 1.042057, -0.078636],
            ),
            (
                HdrPrimaries::Bt2020,
                [1., 0., 0.],
                [0.1985974, 0.9417772, 0.0176017],
            ),
        ] {
            let out = decoder.compose_linear(target, 2., 1).unwrap();
            assert_eq!(
                out.rgba16_le,
                decoder.compose_linear(target, 2., 4).unwrap().rgba16_le
            );
            assert_eq!((out.width, out.height), size);
            assert_eq!(out.headroom, 2.);
            for y in 0..out.height {
                for x in 0..out.width {
                    let (x0, y0) = (x as i32, y as i32);
                    let (u, v) = if process { (11 - y0, 9 - x0) } else { (x0, y0) };
                    let green_a = if (2..10).contains(&u) && (1..9).contains(&v) {
                        2. / 3.
                    } else {
                        0.
                    };
                    let (i, j) = (u - 3, v - 1);
                    let mut red_a = 0.;
                    if i >= 0 && j >= 0 && (!process || (i < 8 && j < 9)) {
                        let (m, n) = if process { (j + 1, 8 - i) } else { (i, j) };
                        for (cx, cy) in [(m + 2, n - 1), (m - 3, n)] {
                            if cx < 0 || cy < 0 || (process && (cx >= 7 || cy >= 8)) {
                                continue;
                            }
                            let (sx, sy) = if process {
                                (7 - cy, 7 - cx)
                            } else {
                                (cx - 1, cy)
                            };
                            if (0..8).contains(&sx) && (0..8).contains(&sy) {
                                let alpha = f64::from(mask[(8 * sy + sx) as usize]) / 255.;
                                red_a += (1. - red_a) * alpha;
                            }
                        }
                    }
                    let mut value = [0.; 4];
                    let a = red_a + green_a * (1. - red_a);
                    if a > 0. {
                        for k in 0..3 {
                            value[k] =
                                (r[k] * red_a + g[k] * 0.8 * green_a * (1. - red_a)) / (2. * a);
                        }
                    }
                    value[3] = a;
                    check(&out, x, y, value);
                }
            }
        }
    }
}

fn single(src: &[u8]) -> heif_core::OverlayItem<'_> {
    Coded(OverlayInput {
        color: src,
        alpha: None,
        premultiplied: false,
    })
}

#[test]
fn limited_monochrome_and_identity_rgb_share_black_and_white() {
    for format in [Format::I400, Format::I444] {
        let bytes = [16, 17, 125, 235].repeat(16 * format.plane_count());
        let mut tile = encode(format, 8, bytes);
        tag(
            &mut tile,
            1,
            8,
            if format == Format::I400 { 6 } else { 0 },
            false,
        );
        let file = mux_overlay_graph(&[
            Canvas {
                size: (8, 8),
                background: [0; 4],
                layers: &[layer(2, 0, 0)],
                transforms: &[],
            },
            single(&tile),
        ])
        .unwrap();
        let image = OverlayDecoder::new(&file, true)
            .unwrap()
            .compose_linear(HdrPrimaries::Srgb, 1., 1)
            .unwrap();
        for (x, grey) in [0., 1. / 219., 109. / 219., 1.].into_iter().enumerate() {
            check(&image, x as u32, 0, [grey, grey, grey, 1.]);
        }
    }
}

#[test]
fn identity_over_grid_inherits_colour_through_nested_backgrounds() {
    use heif_core::DerivedItem;
    // A narrow identity aperture spans two placements of the same tile.
    let mut bytes = vec![0; 64 * 64 * 3];
    for (i, red) in bytes[2 * 64 * 64..].iter_mut().enumerate() {
        *red = (i % 64) as u8 * 4;
    }
    let mut tile = encode(Format::I444, 64, bytes);
    tag(&mut tile, 12, 8, 0, true);
    let file = mux_overlay_graph(&[
        Canvas {
            size: (13, 8),
            background: [0, 65535, 0, 16384],
            layers: &[layer(2, 1, 1)],
            transforms: &[],
        },
        Canvas {
            size: (9, 6),
            background: [0, 0, 65535, 32768],
            layers: &[layer(3, 1, 0)],
            transforms: &[],
        },
        Derived(&[
            DerivedItem::Identity {
                input: 2,
                transforms: &[Crop {
                    left: 62,
                    top: 13,
                    width: 7,
                    height: 5,
                }],
            },
            DerivedItem::Grid {
                size: (112, 64),
                inputs: &[3, 3],
                transforms: &[],
            },
            DerivedItem::Coded(&tile),
        ]),
    ])
    .unwrap();
    let image = OverlayDecoder::new(&file, true)
        .unwrap()
        .compose_linear(HdrPrimaries::Bt2020, 1., 4)
        .unwrap();
    // D65 Display P3 primaries expressed in linear BT.2020.
    let green = [0.1985974, 0.9417772, 0.0176017];
    let blue = [0.0475696, 0.0124789, 0.9836086];
    let ga = 16384. / 65535.;
    let ba = 32768. / 65535.;
    check(&image, 0, 0, [green[0], green[1], green[2], ga]);
    let a = ba + ga * (1. - ba);
    check(
        &image,
        1,
        1,
        std::array::from_fn(|c| {
            if c == 3 {
                a
            } else {
                (blue[c] * ba + green[c] * ga * (1. - ba)) / a
            }
        }),
    );
    for i in 0..7 {
        let red = f64::from((62 + i) % 64 * 4) / 255.;
        check(&image, 2 + i, 1, [0.753833 * red, 0.0457438 * red, 0., 1.]);
    }
}

#[test]
fn invalid_options_and_unsupported_signals_fail_before_blending() {
    let tile = encode(Format::I420, 8, vec![128; 96]);
    let build = |source: &[u8]| {
        mux_overlay_graph(&[
            Canvas {
                size: (8, 8),
                background: [0; 4],
                layers: &[layer(2, 0, 0)],
                transforms: &[],
            },
            single(source),
        ])
    };
    let file = build(&tile).unwrap();
    let decoder = OverlayDecoder::new(&file, true).unwrap();
    for threads in [0, 65, u32::MAX] {
        assert!(matches!(
            decoder.compose_linear(HdrPrimaries::Srgb, 1., threads),
            Err(Invalid("thread count"))
        ));
    }
    for headroom in [
        0.,
        0.999,
        128.01,
        f32::NEG_INFINITY,
        f32::INFINITY,
        f32::NAN,
    ] {
        assert!(matches!(
            decoder.compose_linear(HdrPrimaries::Srgb, headroom, 1),
            Err(Invalid("overlay headroom"))
        ));
    }
    let max = decoder.compose_linear(HdrPrimaries::Srgb, 128., 1).unwrap();
    assert_eq!(max.headroom, 128.);
    for (primaries, transfer) in [(5, 13), (1, 2), (1, 18)] {
        let mut source = tile.clone();
        tag(&mut source, primaries, transfer, 6, true);
        assert!(build(&source).is_err());
        let mut edited = file.clone();
        tag(&mut edited, primaries, transfer, 6, true);
        let decoder = OverlayDecoder::new(&edited, true).unwrap();
        assert!(matches!(
            decoder.compose_linear(HdrPrimaries::Srgb, 1., 1),
            Err(Unsupported(_))
        ));
    }
    // The identity matrix expects full-resolution R, G and B planes.
    // Check both the muxer and a relabelled subsampled file.
    for full in [true, false] {
        let mut source = tile.clone();
        tag(&mut source, 1, 8, 0, full);
        assert!(build(&source).is_err());
        let mut edited = file.clone();
        tag(&mut edited, 1, 8, 0, full);
        let decoder = OverlayDecoder::new(&edited, true).unwrap();
        assert!(decoder.compose_linear(HdrPrimaries::Srgb, 1., 1).is_err());
    }
}

// Small display profile with D50-adapted sRGB colourants and a shared
// identity curve. Specific tests can supply distinct TRCs in each channel.
fn linear_profile() -> [u8; 308] {
    let mut data = [0u8; 308];
    data[..4].copy_from_slice(&308u32.to_be_bytes());
    data[12..24].copy_from_slice(b"mntrRGB XYZ ");
    data[36..40].copy_from_slice(b"acsp");
    data[131] = 7;
    for (i, key) in [
        b"rXYZ", b"gXYZ", b"bXYZ", b"wtpt", b"rTRC", b"gTRC", b"bTRC",
    ]
    .into_iter()
    .enumerate()
    {
        let p = 132 + 12 * i;
        let address = 216 + 20 * i.min(4) as u32;
        data[p..p + 4].copy_from_slice(key);
        data[p + 4..p + 8].copy_from_slice(&address.to_be_bytes());
        data[p + 11] = if i < 4 { 20 } else { 12 };
    }
    for (tag, xyz) in data[216..296].chunks_exact_mut(20).zip([
        [0.436041_f64, 0.222485, 0.013920],
        [0.385113, 0.716905, 0.097067],
        [0.143046, 0.060610, 0.713913],
        [0.9642, 1., 0.8249],
    ]) {
        tag[..4].copy_from_slice(b"XYZ ");
        for (word, v) in tag[8..].chunks_exact_mut(4).zip(xyz) {
            word.copy_from_slice(&((65536. * v).round() as i32).to_be_bytes());
        }
    }
    data[296..300].copy_from_slice(b"curv");
    data
}

#[test]
fn canvas_icc_is_independent_of_the_first_layers_nclx() {
    let mut tile = encode(Format::I444, 8, vec![0; 192]);
    tag(&mut tile, 12, 13, 0, true);
    let icc = linear_profile();
    let file = heif_core::mux_overlay_graph_with_icc(
        &[
            Canvas {
                size: (8, 8),
                background: [0, 32768, 0, 65535],
                layers: &[layer(2, i32::MAX, i32::MIN)],
                transforms: &[],
            },
            single(&tile),
        ],
        &[],
        &[(1, &icc)],
    )
    .unwrap();
    let mut decoder = OverlayDecoder::new(&file, true).unwrap();
    assert_eq!(decoder.image.icc_profile, Some(icc.as_slice()));
    let out = decoder.compose_linear(HdrPrimaries::Srgb, 1., 1).unwrap();
    check(&out, 0, 0, [0., 32768. / 65535., 0., 1.]);
    for (primaries, transfer) in [(12, 2), (1, 13)] {
        decoder.image.item.color = Some(heif_core::Nclx {
            primaries,
            transfer,
            matrix: 0,
            full_range: true,
        });
        assert!(matches!(
            decoder.compose_linear(HdrPrimaries::Srgb, 1., 1),
            Err(Invalid(_))
        ));
    }
}

mod profiles;
