// SPDX-License-Identifier: LGPL-3.0-or-later
//! Two-level derived primaries with independent alpha and ISO gain maps.
use heif_avif::{Format, PlanarImage};
use heif_core::{
    DerivedItem::{self, Coded, Grid, Identity},
    GridTransform::{Crop, Mirror, Rotate},
    IsoGainMapMetadata, Nclx, mux_derived_with_auxiliaries, mux_derived_with_graphs,
};
use std::{env, fs};

const SDR: Nclx = Nclx {
    primaries: 1,
    transfer: 13,
    matrix: 6,
    full_range: true,
};
const HDR: Nclx = Nclx {
    primaries: 9,
    transfer: 16,
    matrix: 9,
    full_range: false,
};

fn graph<'a>(name: &str, a: &'a [u8], b: &'a [u8]) -> Vec<DerivedItem<'a>> {
    if name == "coded" {
        return vec![Coded(a)];
    }
    // Both paths produce a 172x166 raster. Orient, crop and mirror only the
    // base; the independent mask and gain are already in display coordinates.
    let transforms = &[
        Rotate(1),
        Crop {
            left: 10,
            top: 22,
            width: 144,
            height: 128,
        },
        Mirror(1),
    ];
    if name == "iden-grid" {
        vec![
            Identity {
                input: 2,
                transforms,
            },
            Grid {
                size: (172, 166),
                inputs: &[3, 4, 4, 3],
                transforms: &[Rotate(2)],
            },
            Coded(a),
            Coded(b),
        ]
    } else {
        vec![
            Grid {
                size: (172, 166),
                inputs: &[2, 3],
                transforms,
            },
            Grid {
                size: (172, 90),
                inputs: &[4, 5],
                transforms: &[Mirror(0)],
            },
            Grid {
                size: (172, 90),
                inputs: &[5, 4],
                transforms: &[Rotate(2)],
            },
            Coded(a),
            Coded(b),
        ]
    }
}

// Reuse one packet on the left and right. The two mirror operations
// enclose a crop and a quarter turn, each in a different coordinate system.
fn mask_graph(file: &[u8]) -> [DerivedItem<'_>; 3] {
    [
        Identity {
            input: 2,
            transforms: &[
                Rotate(1),
                Crop {
                    left: 0,
                    top: 8,
                    width: 144,
                    height: 128,
                },
                Mirror(1),
            ],
        },
        Grid {
            size: (160, 144),
            inputs: &[3, 3],
            transforms: &[Mirror(0)],
        },
        Coded(file),
    ]
}

fn gain_graph(file: &[u8], channels: u8) -> [DerivedItem<'_>; 3] {
    [
        Grid {
            size: (96, 96),
            inputs: &[2],
            transforms: if channels == 1 {
                &[
                    Rotate(1),
                    Crop {
                        left: 3,
                        top: 5,
                        width: 72,
                        height: 64,
                    },
                    Mirror(1),
                ]
            } else {
                &[
                    Rotate(1),
                    Crop {
                        left: 3,
                        top: 5,
                        width: 63,
                        height: 56,
                    },
                    Mirror(1),
                ]
            },
        },
        Identity {
            input: 3,
            transforms: &[Mirror(0)],
        },
        Coded(file),
    ]
}

fn metadata(channels: u8, reverse: bool) -> IsoGainMapMetadata {
    IsoGainMapMetadata {
        channels,
        use_base_colour_space: true,
        base_hdr_headroom: if reverse { 2. } else { 0. },
        alternate_hdr_headroom: if reverse { 0. } else { 2. },
        gain_map_min: [0.; 3],
        gain_map_max: if channels == 1 {
            [1.; 3]
        } else {
            [1., 1.25, 1.5]
        },
        gamma: [1.; 3],
        base_offset: [1. / 64.; 3],
        alternate_offset: [0.; 3],
    }
}

macro_rules! fixtures {
    ($codec:ident, $graphs:expr) => {{
        use $codec::{
            EncodeMode::Lossless, encode_hdr_with_threads, encode_lossless, encode_planar,
        };
        use $codec::{HdrImage, HdrTransfer};
        let mono = |width, height, format, bytes| {
            encode_planar(
                &PlanarImage {
                    width,
                    height,
                    format,
                    source_color: SDR,
                    bytes,
                },
                Lossless,
            )
            .unwrap()
        };
        let masks = |w: u32, h: u32| {
            [false, true].map(|prem| {
                // Keep associated colour below coverage. These samples describe
                // already-premultiplied input, not a request to multiply again.
                let bytes = (0..w * h)
                    .flat_map(|i| {
                        let value = if prem {
                            3584 + ((i * 73 + 303) & 511)
                        } else {
                            (i * 73 + 303) & 4095
                        };
                        (value as u16).to_le_bytes()
                    })
                    .collect();
                mono(w, h, Format::I400p12, bytes)
            })
        };
        let mask_tiles = $graphs.then(|| masks(96, 144));
        let masks = masks(144, 128);
        let y = mono(
            72,
            64,
            Format::I400,
            (0..72 * 64).map(|i| (i * 17) as u8).collect(),
        );
        let rgb = encode_lossless(
            &(0..63 * 56 * 3)
                .map(|i| (i * 13 + 42) as u8)
                .collect::<Vec<_>>(),
            63,
            56,
        )
        .unwrap();
        let gains = $graphs.then(|| {
            [
                mono(
                    96,
                    96,
                    Format::I400,
                    (0..96 * 96).map(|i| (i * 17) as u8).collect(),
                ),
                encode_lossless(
                    &(0..96 * 96 * 3)
                        .map(|i| (i * 13 + 42) as u8)
                        .collect::<Vec<_>>(),
                    96,
                    96,
                )
                .unwrap(),
            ]
        });
        for (name, curve) in [
            ("sdr", None),
            ("pq", Some(HdrTransfer::Pq)),
            ("hlg", Some(HdrTransfer::Hlg)),
        ] {
            let tile = |t: u32, width: u32, height: u32| {
                let samples =
                    (0..width * height * 3).map(|i| ((t * 59 + i * 7 + i / 53) % 129) as u8);
                if let Some(transfer) = curve {
                    let image = HdrImage {
                        width,
                        height,
                        headroom: 4.,
                        rgb16_le: samples
                            .flat_map(|c| (u16::from(c) * 53).to_le_bytes())
                            .collect(),
                    };
                    encode_hdr_with_threads(&image, HdrPrimaries::Bt2020, transfer, Lossless, 1)
                        .unwrap()
                } else {
                    encode_lossless(&samples.collect::<Vec<_>>(), width, height).unwrap()
                }
            };
            let tiles = [0, 1].map(|t| tile(t, 96, 96));
            let coded = $graphs.then(|| tile(0, 144, 128));
            for kind in [if $graphs { "coded" } else { "iden-grid" }, "grid-grid"] {
                let a = if kind == "coded" {
                    coded.as_ref().unwrap()
                } else {
                    &tiles[0]
                };
                let items = graph(kind, a, &tiles[1]);
                for (mode, mask) in [
                    ("opaque", None),
                    ("straight", Some((masks[0].as_slice(), false))),
                    ("prem", Some((masks[1].as_slice(), true))),
                ] {
                    for (channels, texture) in [(0, None), (1, Some(&y)), (3, Some(&rgb))] {
                        if mask.is_none() && texture.is_none() {
                            continue;
                        }
                        let desc = metadata(channels, curve.is_some());
                        let alt = if curve.is_some() { SDR } else { HDR };
                        if $graphs {
                            for (label, deep_mask, deep_gain) in [
                                ("alpha", true, false),
                                ("gain", false, true),
                                ("both", true, true),
                            ] {
                                if (deep_mask && mask.is_none()) || (deep_gain && texture.is_none())
                                {
                                    continue;
                                }
                                let alpha = mask.map(|(m, prem)| {
                                    let graph = if deep_mask {
                                        mask_graph(&mask_tiles.as_ref().unwrap()[prem as usize])
                                            .to_vec()
                                    } else {
                                        vec![Coded(m)]
                                    };
                                    (graph, prem)
                                });
                                let gain = texture.map(|g| {
                                    if deep_gain {
                                        gain_graph(
                                            &gains.as_ref().unwrap()[usize::from(channels == 3)],
                                            channels,
                                        )
                                        .to_vec()
                                    } else {
                                        vec![Coded(g)]
                                    }
                                });
                                let file = mux_derived_with_graphs(
                                    &items,
                                    alpha
                                        .as_ref()
                                        .map(|(graph, prem)| (graph.as_slice(), *prem)),
                                    gain.as_deref().map(|graph| (graph, &desc, alt)),
                                )
                                .unwrap();
                                fs::write(
                                    format!("{label}-{kind}-{name}-{mode}-{channels}.heif"),
                                    file,
                                )
                                .unwrap();
                            }
                            continue;
                        }
                        let gain = texture.map(|m| (m.as_slice(), &desc, alt));
                        let file = mux_derived_with_auxiliaries(&items, mask, gain).unwrap();
                        fs::write(format!("{kind}-{name}-{mode}-{channels}.heif"), file).unwrap();
                    }
                }
            }
        }
    }};
}

macro_rules! probe {
    ($codec:ident, $args:ident) => {{
        use $codec as codec;
        use $codec::{HdrPrimaries, IsoHdrOptions};
        if matches!($args[1].as_str(), "write" | "write-graphs") {
            fixtures!($codec, $args[1] == "write-graphs");
            return;
        }
        let file = fs::read("image.heif").unwrap();
        let alpha = $args[3] != "opaque";
        let one = $args[4] == "1";
        for threads in [1, 4] {
            let (w, h, samples) = if one {
                let gain = codec::decode_iso_gain_map_with_threads(&file, threads).unwrap();
                (gain.width, gain.height, gain.samples)
            } else {
                let gain = codec::decode_iso_gain_map_rgb_with_threads(&file, threads).unwrap();
                (gain.width, gain.height, gain.rgb)
            };
            assert_eq!((w, h), if one { (72, 64) } else { (63, 56) });
            fs::write(format!("map-{threads}.rust"), samples).unwrap();
            let options = IsoHdrOptions {
                threads,
                display_headroom_stops: Some(1.),
                output_primaries: Some(HdrPrimaries::Bt2020),
            };
            let pixels = if alpha {
                let out = codec::decode_iso_hdr_rgba_with_options(&file, options).unwrap();
                assert_eq!((out.width, out.height, out.headroom), (144, 128, 2.));
                out.rgba16_le
            } else {
                let out = codec::decode_iso_hdr_with_options(&file, options).unwrap();
                assert_eq!((out.width, out.height, out.headroom), (144, 128, 2.));
                out.rgb16_le
            };
            fs::write(format!("hdr-{threads}.rust"), pixels).unwrap();
        }
    }};
}

fn main() {
    let args: Vec<_> = env::args().collect();
    match args[2].as_str() {
        "heic" => probe!(heif_heic, args),
        "avif" => probe!(heif_avif, args),
        _ => panic!("codec"),
    }
}
