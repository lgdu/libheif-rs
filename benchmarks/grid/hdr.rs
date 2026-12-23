// SPDX-License-Identifier: LGPL-3.0-or-later
//! Real transformed ISO gain-map files, read through the public Rust APIs.
use heif_core::{
    GridTransform::{Crop, Mirror, Rotate},
    GridView, IsoGainMapMetadata, Nclx, mux_iso_gain_map_grid_with_transforms,
};
use std::fs;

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

macro_rules! verify {
    ($codec:ident) => {{
        use $codec::{
            EncodeMode::Lossless, Format, HdrImage, HdrPrimaries, HdrTransfer, IsoHdrOptions,
            PlanarImage, decode_iso_hdr_rgba_with_options, decode_iso_hdr_with_options,
            encode_hdr_with_threads, encode_lossless, encode_planar,
        };
        let mono = |width: u32, height: u32, format: Format, bytes: Vec<u8>| {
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
        let mask = mono(
            144,
            128,
            Format::I400p12,
            (0..144 * 128)
                .flat_map(|i| (((i * 73 + 303) & 4095) as u16).to_le_bytes())
                .collect(),
        );
        for (name, transfer) in [
            ("sdr", None),
            ("pq", Some(HdrTransfer::Pq)),
            ("hlg", Some(HdrTransfer::Hlg)),
        ] {
            let hdr = transfer.is_some();
            let tiles: Vec<_> = (0..4)
                .map(|t| {
                    let samples =
                        (0..96 * 96 * 3).map(|i| ((t * 59 + i * 29 + i / 53) % 201) as u8);
                    if let Some(curve) = transfer {
                        let image = HdrImage {
                            width: 96,
                            height: 96,
                            headroom: 4.,
                            rgb16_le: samples
                                .flat_map(|code| (u16::from(code) * 159).to_le_bytes())
                                .collect(),
                        };
                        encode_hdr_with_threads(&image, HdrPrimaries::Bt2020, curve, Lossless, 1)
                            .unwrap()
                    } else {
                        encode_lossless(&samples.collect::<Vec<_>>(), 96, 96).unwrap()
                    }
                })
                .collect();
            let refs: Vec<_> = tiles.iter().map(Vec::as_slice).collect();
            let crop = Crop {
                left: 2,
                top: 4,
                width: 88,
                height: 88,
            };
            for channels in [1, 3] {
                // Integral 2x scalar and fractional 16/7x RGB gain sampling.
                let gain = if channels == 1 {
                    mono(
                        72,
                        64,
                        Format::I400,
                        (0..72 * 64).map(|v| (v * 17) as u8).collect(),
                    )
                } else {
                    let rgb: Vec<u8> = (0..63 * 56 * 3).map(|v| (v * 13 + 42) as u8).collect();
                    encode_lossless(&rgb, 63, 56).unwrap()
                };
                let metadata = IsoGainMapMetadata {
                    channels,
                    use_base_colour_space: true,
                    base_hdr_headroom: if hdr { 2. } else { 0. },
                    alternate_hdr_headroom: if hdr { 0. } else { 2. },
                    gain_map_min: [0.; 3],
                    gain_map_max: if channels == 1 {
                        [1.; 3]
                    } else {
                        [1., 1.25, 1.5]
                    },
                    gamma: [1.; 3],
                    base_offset: [1. / 64.; 3],
                    alternate_offset: [0.; 3],
                };
                for odd in [0u32, 1] {
                    let view = GridView {
                        size: (172, 166),
                        canvas: &[
                            Rotate(1),
                            Crop {
                                left: 10 + odd,
                                top: 22 + odd,
                                width: 144,
                                height: 128,
                            },
                            Mirror(1),
                        ],
                        tiles: &[
                            &[crop, Mirror(1)],
                            &[Rotate(2), crop],
                            &[crop, Rotate(1)],
                            &[Mirror(0), crop],
                        ],
                    };
                    for alpha in [false, true] {
                        let file = mux_iso_gain_map_grid_with_transforms(
                            &refs,
                            view,
                            &gain,
                            alpha.then_some((mask.as_slice(), false)),
                            &metadata,
                            if hdr { SDR } else { HDR },
                        )
                        .unwrap();
                        let tag = format!("{name}-{channels}-{odd}-{}", u8::from(alpha));
                        fs::write(format!("{tag}.heif"), &file).unwrap();
                        for threads in [1, 4] {
                            let options = IsoHdrOptions {
                                threads,
                                display_headroom_stops: Some(1.),
                                output_primaries: Some(HdrPrimaries::Bt2020),
                            };
                            let pixels = if alpha {
                                let out = decode_iso_hdr_rgba_with_options(&file, options).unwrap();
                                assert_eq!((out.width, out.height, out.headroom), (144, 128, 2.));
                                out.rgba16_le
                            } else {
                                let out = decode_iso_hdr_with_options(&file, options).unwrap();
                                assert_eq!((out.width, out.height, out.headroom), (144, 128, 2.));
                                out.rgb16_le
                            };
                            fs::write(format!("{tag}-{threads}.rust"), pixels).unwrap();
                        }
                    }
                }
            }
        }
    }};
}

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("heic") => verify!(heif_heic),
        Some("avif") => verify!(heif_avif),
        _ => panic!("codec"),
    }
}
