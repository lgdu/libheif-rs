// SPDX-License-Identifier: LGPL-3.0-or-later
//! Independent Apple gain and coverage graphs over a derived HEVC primary.
use super::*;
use crate::{EncodeMode::Lossless, PlanarImage, encode_lossless, encode_planar};
use heif_core::{
    DerivedItem::{self, Coded, Grid, Identity},
    GridTransform::{Crop, Mirror, Rotate},
    mux_derived_with_apple_gain_map as mux,
};

fn mono(n: u32, format: Format, bytes: Vec<u8>) -> Vec<u8> {
    encode_planar(
        &PlanarImage {
            width: n,
            height: n,
            format,
            source_color: heif_pixels::ENCODE_COLOR,
            bytes,
        },
        Lossless,
    )
    .unwrap()
}

// Use opposite child and parent turns on the base. Vertical and horizontal
// mirrors cancel independently on coverage and gain. Each output is then a
// centred crop, checked against a second encode of the visible source data.
fn base(file: &[u8]) -> [DerivedItem<'_>; 3] {
    [
        Identity {
            input: 2,
            transforms: &[
                Rotate(1),
                Crop {
                    left: 8,
                    top: 8,
                    width: 128,
                    height: 128,
                },
            ],
        },
        Grid {
            size: (144, 144),
            inputs: &[3],
            transforms: &[Rotate(3)],
        },
        Coded(file),
    ]
}

fn coverage(file: &[u8]) -> [DerivedItem<'_>; 3] {
    [
        Grid {
            size: (144, 144),
            inputs: &[2],
            transforms: &[
                Mirror(1),
                Crop {
                    left: 8,
                    top: 8,
                    width: 128,
                    height: 128,
                },
            ],
        },
        Identity {
            input: 3,
            transforms: &[Mirror(1)],
        },
        Coded(file),
    ]
}

fn texture(file: &[u8]) -> [DerivedItem<'_>; 3] {
    [
        Identity {
            input: 2,
            transforms: &[
                Mirror(0),
                Crop {
                    left: 4,
                    top: 4,
                    width: 64,
                    height: 64,
                },
            ],
        },
        Grid {
            size: (72, 72),
            inputs: &[3],
            transforms: &[Mirror(0)],
        },
        Coded(file),
    ]
}

fn crop(image: &[u8], n: usize, channels: usize) -> Vec<u8> {
    let edge = n / 18;
    image
        .chunks_exact(n * channels)
        .skip(edge)
        .take(n - 2 * edge)
        .flat_map(|row| &row[edge * channels..(n - edge) * channels])
        .copied()
        .collect()
}

fn save(label: &str, file: &[u8], rgba: &[u8]) {
    if let Some(dir) = std::env::var_os("HEIF_P20_APPLE_OUTPUT") {
        let dir = std::path::Path::new(&dir);
        std::fs::write(dir.join(format!("{label}.heic")), file).unwrap();
        std::fs::write(dir.join(format!("{label}.rgba16")), rgba).unwrap();
    }
}

#[test]
fn layered_apple_hdr_matches_flat_renditions() {
    let rgb = (0..144 * 144 * 3)
        .map(|i| ((i * 23 + i / 53) % 213) as u8)
        .collect::<Vec<_>>();
    let gain = (0..72 * 72)
        .map(|i| ((i * 27 + i / 17) % 256) as u8)
        .collect::<Vec<_>>();
    let pixels = encode_lossless(&rgb, 144, 144).unwrap();
    let plain = encode_lossless(&crop(&rgb, 144, 3), 128, 128).unwrap();
    let y8 = mono(72, Format::I400, gain.clone());
    let values = crop(&gain, 72, 1);
    let small = mono(64, Format::I400, values.clone());
    let flat = mux(&[Coded(&plain)], None, &[Coded(&small)], 4.5).unwrap();
    let opaque = mux(&base(&pixels), None, &texture(&y8), 4.5).unwrap();
    save(
        "opaque",
        &opaque,
        &decode_hdr_rgba(&opaque).unwrap().rgba16_le,
    );
    let expected = decode_hdr(&flat).unwrap();
    assert!(crate::decode(&opaque).unwrap().rgb == crop(&rgb, 144, 3));
    for threads in [1, 4] {
        let actual = decode_hdr_with_threads(&opaque, threads).unwrap();
        assert_eq!(
            (actual.width, actual.height, actual.headroom),
            (128, 128, 4.5)
        );
        assert!(actual.rgb16_le == expected.rgb16_le);
    }
    for (depth, format) in [
        (8, Format::I400),
        (10, Format::I400p10),
        (12, Format::I400p12),
    ] {
        let max = (1u32 << depth) - 1;
        let codes = (0..144 * 144)
            .map(|i| (i * 29 + i / 41) & max)
            .collect::<Vec<_>>();
        let mask = codes
            .iter()
            .flat_map(|&v| {
                (v as u16)
                    .to_le_bytes()
                    .into_iter()
                    .take(format.bytes_per_sample())
            })
            .collect::<Vec<_>>();
        let alpha = mono(144, format, mask.clone());
        let mask = crop(&mask, 144, format.bytes_per_sample());
        let compact = mono(128, format, mask);
        for prem in [false, true] {
            let frame = rgb
                .iter()
                .enumerate()
                .map(|(i, &v)| {
                    if prem {
                        ((u32::from(v) * codes[i / 3] + max / 2) / max) as u8
                    } else {
                        v
                    }
                })
                .collect::<Vec<_>>();
            let pixels = encode_lossless(&frame, 144, 144).unwrap();
            let plain = encode_lossless(&crop(&frame, 144, 3), 128, 128).unwrap();
            let flat = mux(
                &[Coded(&plain)],
                Some((&[Coded(&compact)], prem)),
                &[Coded(&small)],
                4.5,
            )
            .unwrap();
            let expected = decode_hdr_rgba(&flat).unwrap();
            assert_eq!(
                (expected.width, expected.height, expected.headroom),
                (128, 128, 4.5)
            );
            for (i, p) in expected.rgba16_le.chunks_exact(8).enumerate() {
                let code = codes[(8 + i / 128) * 144 + 8 + i % 128];
                assert_eq!(
                    u16::from_le_bytes([p[6], p[7]]) as u32,
                    (code * 65535 + max / 2) / max
                );
                if prem && code == 0 {
                    assert_eq!(&p[..6], &[0; 6]);
                }
            }
            let graph = base(&pixels);
            let grad = texture(&y8);
            let mask = coverage(&alpha);
            let one = [Coded(&plain)];
            let map = [Coded(&small)];
            for (tag, color, gain) in [
                ("all", &graph[..], &grad[..]),
                ("coded-base", &one[..], &grad[..]),
                ("coded-gain", &graph[..], &map[..]),
            ] {
                let data = mux(color, Some((&mask, prem)), gain, 4.5).unwrap();
                let rendered = decode_hdr_rgba(&data).unwrap();
                save(
                    &format!("{tag}-{depth}-{}", u8::from(prem)),
                    &data,
                    &rendered.rgba16_le,
                );
                assert!(rendered.rgba16_le == expected.rgba16_le);
                let index = ImageIndex::parse(&data).unwrap();
                assert!(index.iso_gain_map().unwrap().is_none());
                assert!(decode_hdr(&data).is_err());
                assert!(index.has_derived_alpha());
                let lookup = decode_gain_map(&data).unwrap();
                assert_eq!(lookup.headroom, Some(4.5));
                assert_eq!((lookup.width, lookup.height), (64, 64));
                assert!(lookup.samples == values);
                let parallel = decode_hdr_rgba_with_threads(&data, 4).unwrap();
                assert!(
                    parallel.rgba16_le == expected.rgba16_le,
                    "{tag} {depth} {prem} parallel"
                );
            }
        }
    }
    for h in [0., 0.99, 128.1, f32::NAN, f32::INFINITY] {
        assert!(mux(&base(&pixels), None, &texture(&y8), h).is_err());
    }
    assert!(mux(&base(&pixels), None, &[Coded(&y8)], 2.).is_err());
    assert!(mux(&base(&pixels), None, &[Coded(&plain)], 2.).is_err());
}
