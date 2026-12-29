// SPDX-License-Identifier: LGPL-3.0-or-later
//! Check what the encoders stored, separately from the HDR renderer.
use super::*;
use crate::{
    WideFormat, decode_iso_gain_map, decode_iso_hdr, decode_iso_hdr_rgba,
    decode_iso_hdr_rgba_with_threads, decode_rgba, decode_wide_rgba,
};
use heif_core::ImageIndex;

#[path = "presentation.rs"]
mod presentation;

#[path = "layers.rs"]
mod layers;

#[path = "wide.rs"]
mod wide;

fn gain(samples: &[u8], width: u32, height: u32, reverse: bool) -> IsoGainInput<'_> {
    IsoGainInput {
        width,
        height,
        samples,
        metadata: IsoGainMapMetadata {
            base_hdr_headroom: if reverse { 2. } else { 0. },
            alternate_hdr_headroom: if reverse { 0. } else { 2. },
            channels: 1,
            use_base_colour_space: true,
            gain_map_min: [0.; 3],
            gain_map_max: [2.; 3],
            gamma: [1.; 3],
            base_offset: [1. / 64.; 3],
            alternate_offset: [0.; 3],
        },
    }
}

fn lossless() -> IsoEncodeOptions {
    IsoEncodeOptions {
        base: EncodeMode::Lossless,
        ..Default::default()
    }
}

fn le(bytes: &[u8]) -> u16 {
    u16::from_le_bytes([bytes[0], bytes[1]])
}

#[test]
fn coverage_is_validated_before_compression() {
    let base = IsoBase::Sdr {
        rgb: &[10; 6],
        width: 2,
        height: 1,
    };
    let map = gain(&[0, 255], 2, 1, false);
    for (bits, bytes) in [
        (7, &[0, 0][..]),
        (16, &[0; 4]),
        (8, &[1]),
        (8, &[1; 3]),
        (10, &[0, 0, 1]),
        (10, &[1, 0, 0, 4]),
        (12, &[0, 16, 0, 0]),
        (12, &[0; 6]),
    ] {
        let alpha = IsoAlphaInput {
            samples: bytes,
            bit_depth: bits,
            mode: AlphaMode::Premultiplied,
        };
        assert_eq!(
            encode_iso_gain_map_with_alpha(base, map, alpha, lossless()),
            Err(Invalid(if matches!(bits, 8 | 10 | 12) {
                "alpha samples"
            } else {
                "alpha depth"
            }))
        );
    }
    let alpha = IsoAlphaInput {
        samples: &[0, 255],
        bit_depth: 8,
        mode: AlphaMode::Straight,
    };
    for workers in [0, 2, 5] {
        assert!(
            encode_iso_gain_map_with_alpha_and_tile_workers(base, map, alpha, lossless(), workers)
                .is_err()
        );
    }
}

#[test]
fn sdr_association_matches_original_coverage_across_tiles_and_padding() {
    for (w, h, tiled, bits) in [(5, 3, false, 8), (67, 65, false, 10), (128, 128, true, 12)] {
        let max = (1u32 << bits) - 1;
        let n = w * h;
        let colors: Vec<_> = (0..n)
            .flat_map(|i| [(i * 13 + 81) as u8, (i * 101 + 33) as u8, 219])
            .collect();
        let samples: Vec<_> = (0..n).map(|i| ((i * 103) & max) as u16).collect();
        let coverage: Vec<_> = samples
            .iter()
            .flat_map(|v| {
                v.to_le_bytes()
                    .into_iter()
                    .take(if bits == 8 { 1 } else { 2 })
            })
            .collect();
        let gains: Vec<_> = (0..n).map(|i| (i * 113 + 23) as u8).collect();
        let map = gain(&gains, w, h, false);
        let base = IsoBase::Sdr {
            rgb: &colors,
            width: w,
            height: h,
        };
        let options = IsoEncodeOptions {
            tile_size: tiled.then_some((64, 64)),
            threads: if tiled { 4 } else { 1 },
            ..lossless()
        };
        for mode in [AlphaMode::Straight, AlphaMode::Premultiplied] {
            let prem = mode == AlphaMode::Premultiplied;
            let alpha = IsoAlphaInput {
                samples: &coverage,
                bit_depth: bits,
                mode,
            };
            let file = encode_iso_gain_map_with_alpha_and_tile_workers(
                base,
                map,
                alpha,
                options,
                options.threads,
            )
            .unwrap();
            let index = ImageIndex::parse(&file).unwrap();
            let mask = index.alpha_image_id(index.primary_id()).unwrap().unwrap();
            assert_eq!(
                index
                    .references()
                    .any(|r| &r.kind == b"prem" && r.from == index.primary_id() && r.to == mask),
                prem
            );
            assert_eq!(decode_iso_gain_map(&file).unwrap().samples, gains);
            assert!(decode_iso_hdr(&file).is_err());
            let image = decode_rgba(&file).unwrap();
            assert_eq!(
                (image.width, image.height, image.premultiplied),
                (w, h, prem)
            );
            let linear = decode_iso_hdr_rgba(&file).unwrap();
            assert_eq!(
                linear.rgba16_le,
                decode_iso_hdr_rgba_with_threads(&file, 4)
                    .unwrap()
                    .rgba16_le
            );
            assert_eq!(linear.headroom, 4.);
            for (i, (&a, pixel)) in samples.iter().zip(image.rgba.chunks_exact(4)).enumerate() {
                let ratio = f64::from(a) / f64::from(max);
                assert_eq!(pixel[3], (ratio * 255.).round() as u8);
                for (c, &v) in pixel[..3].iter().enumerate() {
                    let input = colors[3 * i + c];
                    assert_eq!(
                        v,
                        if prem {
                            (f64::from(input) * ratio).round() as u8
                        } else {
                            input
                        }
                    );
                }
                let p = &linear.rgba16_le[8 * i..8 * i + 8];
                assert_eq!(le(&p[6..]), (65535. * ratio).round() as u16);
                if a == 0 {
                    assert_eq!(p[..6] == [0; 6], prem);
                }
            }
        }
    }
}

#[test]
fn pq_and_hlg_premultiply_nonlinear_rgb_before_subsampling() {
    let (width, height) = (64, 64);
    let source = HdrPrimaries::Bt2020;
    let hdr = HdrImage {
        width,
        height,
        headroom: 4.,
        rgb16_le: [2211u16, 12218, 38675]
            .map(u16::to_le_bytes)
            .as_flattened()
            .repeat(4096),
    };
    let ramp: Vec<_> = (0..4096u16).flat_map(u16::to_le_bytes).collect();
    let alpha = IsoAlphaInput {
        samples: &ramp,
        bit_depth: 12,
        mode: AlphaMode::Premultiplied,
    };
    let map = gain(&[128; 4096], width, height, true);
    for transfer in [HdrTransfer::Pq, HdrTransfer::Hlg] {
        let base = IsoBase::Hdr {
            image: &hdr,
            source,
            transfer,
        };
        let options = IsoEncodeOptions {
            alternate: heif_pixels::ENCODE_COLOR,
            ..lossless()
        };
        let file = encode_iso_gain_map_with_alpha(base, map, alpha, options).unwrap();
        let signal = hdr.to_bt2020_10bit(source, transfer).unwrap();
        // Check Y and both chroma planes independently. A limited-range
        // Y code (black is 64) must never be multiplied by coverage.
        let grid = ImageIndex::parse(&file)
            .unwrap()
            .iso_primary_grid()
            .unwrap();
        let tile = &grid.tiles[0];
        crate::with_tile(tile, 1, None, |picture| {
            let view = picture.view();
            let yuv = |i: usize| {
                let [r, g, b] = [0, 2, 4].map(|k| {
                    let code = le(&signal.bytes[6 * i + k..]);
                    (f64::from(code) * i as f64 / 4095.).round() / 1023.
                });
                let y = 0.2627 * r + 0.6780 * g + 0.0593 * b;
                [y, (b - y) / 1.8814, (r - y) / 1.4746]
            };
            for y in 0..64 {
                let row = view.row(0, y).unwrap();
                for (x, word) in row.chunks_exact(2).enumerate() {
                    let expected = (64. + 876. * yuv(64 * y + x)[0]).round();
                    assert_eq!(u16::from_ne_bytes([word[0], word[1]]), expected as u16);
                }
            }
            for plane in [1, 2] {
                for y in 0..32 {
                    let row = view.row(plane, y).unwrap();
                    for (x, word) in row.chunks_exact(2).enumerate() {
                        let start = 128 * y + 2 * x;
                        let sum: f64 = [0, 1, 64, 65].map(|k| yuv(start + k)[plane]).iter().sum();
                        let expected = (512. + 896. * sum / 4.).round();
                        assert_eq!(u16::from_ne_bytes([word[0], word[1]]), expected as u16);
                    }
                }
            }
        })
        .unwrap();
        let (wide, stored) = decode_wide_rgba(&file, WideFormat::RgbaLe).unwrap();
        assert!(stored);
        assert_eq!(wide.bit_depth, 12);
        assert!(
            wide.bytes
                .chunks_exact(8)
                .enumerate()
                .all(|(i, p)| le(&p[6..]) == i as u16)
        );
        let decoded = decode_iso_hdr_rgba(&file).unwrap();
        assert_eq!(decoded.headroom, 1.);
        assert_eq!(&decoded.rgba16_le[..8], &[0; 8]);
        assert_eq!(&decoded.rgba16_le[decoded.rgba16_le.len() - 2..], &[255; 2]);
    }
}

#[test]
fn lossy_colour_does_not_quantize_the_mask() {
    let (width, height) = (97, 71);
    let rgb = [131, 66, 27].repeat(97 * 71);
    let coverage: Vec<_> = (0..97 * 71)
        .flat_map(|i| ((i & 1023) as u16).to_le_bytes())
        .collect();
    let base = IsoBase::Sdr {
        rgb: &rgb,
        width,
        height,
    };
    let alpha = IsoAlphaInput {
        samples: &coverage,
        bit_depth: 10,
        mode: AlphaMode::Premultiplied,
    };
    let samples = vec![192; 97 * 71];
    let file = encode_iso_gain_map_with_alpha(
        base,
        gain(&samples, width, height, false),
        alpha,
        IsoEncodeOptions::default(),
    )
    .unwrap();
    let image = decode_iso_hdr_rgba(&file).unwrap();
    for (pixel, mask) in image
        .rgba16_le
        .chunks_exact(8)
        .zip(coverage.chunks_exact(2))
    {
        assert_eq!(
            le(&pixel[6..]),
            (f64::from(le(mask)) * 65535. / 1023.).round() as u16
        );
    }
}

#[test]
fn tiled_base_and_gain_match_flat_hdr_and_sdr() {
    let (width, height) = (256u32, 128u32);
    let n = (width * height) as usize;
    let rgb: Vec<_> = (0..n * 3).map(|i| (i * 71 + i / 95) as u8).collect();
    let hdr = HdrImage {
        width,
        height,
        headroom: 4.,
        rgb16_le: rgb
            .iter()
            .flat_map(|v| (u16::from(*v) * 211).to_le_bytes())
            .collect(),
    };
    let a: Vec<_> = (0..n)
        .flat_map(|i| (512 + (i % 512) as u16).to_le_bytes())
        .collect();
    let coverage = IsoAlphaInput {
        samples: &a,
        bit_depth: 10,
        mode: AlphaMode::Premultiplied,
    };
    for (name, base, reverse) in [
        (
            "sdr",
            IsoBase::Sdr {
                width,
                height,
                rgb: &rgb,
            },
            false,
        ),
        (
            "pq",
            IsoBase::Hdr {
                image: &hdr,
                source: HdrPrimaries::Bt2020,
                transfer: HdrTransfer::Pq,
            },
            true,
        ),
        (
            "hlg",
            IsoBase::Hdr {
                image: &hdr,
                source: HdrPrimaries::Bt2020,
                transfer: HdrTransfer::Hlg,
            },
            true,
        ),
    ] {
        let mut opts = IsoEncodeOptions {
            threads: 2,
            ..lossless()
        };
        if reverse {
            opts.alternate = heif_pixels::ENCODE_COLOR;
        }
        let grid = IsoEncodeOptions {
            tile_size: Some((128, 64)),
            ..opts
        };
        for channels in [1u8, 3] {
            let samples = (0..n / 4 * channels as usize)
                .map(|i| (i * 29 + i / 131) as u8)
                .collect::<Vec<_>>();
            let mut map = gain(&samples, 128, 64, reverse);
            map.metadata.channels = channels;
            let flat = encode_iso_gain_map(base, map, opts).unwrap();
            let tiled = encode_iso_gain_map_tiled(base, map, None, grid, (64, 64), 2).unwrap();
            let index = ImageIndex::parse(&tiled).unwrap();
            assert_eq!(index.iso_primary_grid().unwrap().tiles.len(), 4);
            if channels == 1 {
                assert_eq!(decode_iso_gain_map(&tiled).unwrap().samples, samples);
            } else {
                assert_eq!(crate::decode_iso_gain_map_rgb(&tiled).unwrap().rgb, samples);
            }
            let expected = decode_iso_hdr(&flat).unwrap();
            let actual = crate::decode_iso_hdr_with_threads(&tiled, 2).unwrap();
            assert_eq!(
                (actual.width, actual.height, actual.headroom),
                (width, height, expected.headroom)
            );
            assert!(
                actual.rgb16_le == expected.rgb16_le,
                "{name} {channels} gain"
            );
            let flat_alpha = encode_iso_gain_map_with_alpha(base, map, coverage, opts).unwrap();
            let tiled_alpha =
                encode_iso_gain_map_tiled(base, map, Some(coverage), grid, (64, 64), 2).unwrap();
            let expected = decode_iso_hdr_rgba(&flat_alpha).unwrap();
            let actual = decode_iso_hdr_rgba_with_threads(&tiled_alpha, 2).unwrap();
            assert!(
                actual.rgba16_le == expected.rgba16_le,
                "{name} {channels} alpha"
            );
            if let Some(dir) = std::env::var_os("HEIF_P16_OUTPUT") {
                let dir = std::path::Path::new(&dir);
                let codec = if cfg!(heif_av1) { "avif" } else { "heic" };
                for (tag, packet) in [
                    ("flat", flat),
                    ("grid", tiled),
                    ("flat-a", flat_alpha),
                    ("grid-a", tiled_alpha),
                ] {
                    std::fs::write(dir.join(format!("{name}-{channels}-{tag}.{codec}")), packet)
                        .unwrap();
                }
            }
        }
    }
}

#[test]
fn tiled_gain_checks_both_layouts_before_compression() {
    let buf = vec![50; 128 * 128 * 3];
    let base = IsoBase::Sdr {
        width: 128,
        height: 128,
        rgb: &buf,
    };
    let gain = gain(&buf[..128 * 128], 128, 128, false);
    for bad in [(0, 64), (32, 64), (65, 64), (65536, 128), (65534, 65534)] {
        let bad_base = IsoEncodeOptions {
            tile_size: Some(bad),
            ..lossless()
        };
        assert!(encode_iso_gain_map_tiled(base, gain, None, bad_base, (64, 64), 1).is_err());
        assert!(encode_iso_gain_map_tiled(base, gain, None, lossless(), bad, 1).is_err());
    }
}

fn p182_output(label: &str, packet: &[u8]) {
    if let Some(dir) = std::env::var_os("HEIF_P18_GRID_OUTPUT") {
        let codec = if cfg!(heif_av1) { "avif" } else { "heic" };
        std::fs::write(
            std::path::Path::new(&dir).join(format!("{label}.{codec}")),
            packet,
        )
        .unwrap();
    }
}

#[test]
fn p182_independent_crop_and_rotation_match_flat_coverage() {
    use GridTransform::{Crop, Rotate};
    // Rotate the visible area into a separate packed raster independently
    // of grid parsing, scaling or encoding. Left and top differ by image.
    let rotate =
        |src: &[u8], pitch: usize, left: usize, top: usize, w: usize, h: usize, step: usize| {
            let mut out = Vec::new();
            for x in (left..left + w).rev() {
                for y in top..top + h {
                    let at = (y * pitch + x) * step;
                    out.extend_from_slice(&src[at..at + step]);
                }
            }
            out
        };
    let rgb: Vec<_> = (0..185 * 125 * 3)
        .map(|n| (n * 29 + n / 251) as u8)
        .collect();
    let samples: Vec<_> = (0..123 * 83 * 3)
        .map(|n| (n * 11 + n / 151) as u8)
        .collect();
    let display = rotate(&rgb, 185, 3, 1, 180, 120, 3);
    let texture = rotate(&samples, 123, 1, 2, 120, 80, 3);
    let mut map = gain(&samples, 123, 83, false);
    map.metadata.channels = 3;
    map.metadata.use_base_colour_space = false;
    let alt = Nclx {
        primaries: 9,
        ..lossless().alternate
    };
    let options = IsoEncodeOptions {
        threads: 2,
        alternate: alt,
        ..lossless()
    };
    let base = IsoBase::Sdr {
        width: 185,
        height: 125,
        rgb: &rgb,
    };
    let grids = IsoGridOptions {
        gain_tile_size: (128, 64),
        alpha_tile_size: Some((64, 128)),
        base_transforms: &[
            Crop {
                left: 3,
                top: 1,
                width: 180,
                height: 120,
            },
            Rotate(1),
        ],
        gain_transforms: &[
            Crop {
                left: 1,
                top: 2,
                width: 120,
                height: 80,
            },
            Rotate(1),
        ],
    };
    let tiled = IsoEncodeOptions {
        tile_size: Some((96, 64)),
        ..options
    };
    assert!(encode_iso_gain_map_grids(base, map, None, tiled, grids, 2).is_err());
    for bits in [10, 12] {
        let mask: Vec<_> = (0..185 * 125)
            .flat_map(|i| ((i * 17 % (1 << bits)) as u16).to_le_bytes())
            .collect();
        let a = IsoAlphaInput {
            samples: &mask,
            bit_depth: bits,
            mode: AlphaMode::Premultiplied,
        };
        for bad in [
            IsoGridOptions {
                alpha_tile_size: None,
                ..grids
            },
            IsoGridOptions {
                alpha_tile_size: Some((63, 64)),
                ..grids
            },
            IsoGridOptions {
                // Even AVIF's independent axes must cover at least 1/8
                // of the displayed base width (120 / 8 = 15).
                gain_transforms: &[Crop {
                    left: 0,
                    top: 0,
                    width: 14,
                    height: 80,
                }],
                ..grids
            },
            IsoGridOptions {
                base_transforms: &[Rotate(1), Rotate(2)],
                ..grids
            },
        ] {
            assert!(encode_iso_gain_map_grids(base, map, Some(a), tiled, bad, 2).is_err());
        }
        let independent = IsoGridOptions {
            gain_transforms: &[],
            ..grids
        };
        let result = encode_iso_gain_map_grids(base, map, Some(a), tiled, independent, 2);
        if cfg!(heif_av1) {
            let file = result.unwrap();
            let raw = crate::decode_iso_gain_map_rgb(&file).unwrap();
            assert_eq!((raw.width, raw.height), (123, 83));
            assert_eq!(raw.rgb, samples);
            let output = decode_iso_hdr_rgba(&file).unwrap();
            assert_eq!((output.width, output.height), (120, 180));
        } else {
            // HEIC still requires the same aspect ratio.
            assert!(result.is_err());
        }
        let file = encode_iso_gain_map_grids(base, map, Some(a), tiled, grids, 2).unwrap();
        p182_output(&format!("iso-rotate-{bits}"), &file);
        let index = ImageIndex::parse(&file).unwrap();
        let primary = index.primary_id();
        let alpha = index.alpha_image_id(primary).unwrap().unwrap();
        let children: Vec<_> = index
            .references()
            .filter(|r| &r.kind == b"dimg" && &index.item(r.from).unwrap().kind == b"tmap")
            .map(|r| r.to)
            .collect();
        assert_eq!(children.len(), 2);
        assert_eq!(children[0], primary);
        let grid = index.iso_primary_grid().unwrap();
        assert_eq!((grid.rows, grid.columns), (2, 2));
        for (id, rows, cols) in [(children[1], 2, 1), (alpha, 1, 3)] {
            let (r, c, _) = index.grid_inputs(id).unwrap();
            assert_eq!((r, c), (rows, cols));
        }
        let plane = rotate(&mask, 185, 3, 1, 180, 120, 2);
        let flat = encode_iso_gain_map_with_alpha(
            IsoBase::Sdr {
                width: 120,
                height: 180,
                rgb: &display,
            },
            IsoGainInput {
                width: 80,
                height: 120,
                samples: &texture,
                ..map
            },
            IsoAlphaInput {
                samples: &plane,
                ..a
            },
            options,
        )
        .unwrap();
        let decoded = crate::decode_planar_with_alpha(&file).unwrap();
        assert_eq!(decoded.alpha_bit_depth, bits);
        assert!(decoded.alpha == plane);
        assert!(crate::decode_iso_gain_map_rgb(&file).unwrap().rgb == texture);
        let expected = decode_iso_hdr_rgba(&flat).unwrap();
        for threads in [1, 4] {
            let actual = decode_iso_hdr_rgba_with_threads(&file, threads).unwrap();
            assert!(actual.rgba16_le == expected.rgba16_le);
        }
    }
}

#[test]
fn p182_pq_and_hlg_partial_tiles_match_flat() {
    let (width, height) = (132, 130);
    let n = (width * height) as usize;
    let hdr = HdrImage {
        width,
        height,
        headroom: 4.,
        rgb16_le: (0..3 * n)
            .flat_map(|n| ((n * 7 + n / 32) as u16).to_le_bytes())
            .collect(),
    };
    let a: Vec<_> = (0..n)
        .flat_map(|i| ((i % 4096) as u16).to_le_bytes())
        .collect();
    let mask = IsoAlphaInput {
        samples: &a,
        bit_depth: 12,
        mode: AlphaMode::Premultiplied,
    };
    let bytes: Vec<_> = (0..n / 4).map(|i| (i * 13 + i / 45) as u8).collect();
    let map = gain(&bytes, 66, 65, true);
    let opts = IsoEncodeOptions {
        threads: 2,
        alternate: heif_pixels::ENCODE_COLOR,
        ..lossless()
    };
    for (label, transfer) in [("pq", HdrTransfer::Pq), ("hlg", HdrTransfer::Hlg)] {
        let base = IsoBase::Hdr {
            image: &hdr,
            source: HdrPrimaries::Bt2020,
            transfer,
        };
        let file = encode_iso_gain_map_tiled(
            base,
            map,
            Some(mask),
            IsoEncodeOptions {
                tile_size: Some((128, 128)),
                ..opts
            },
            (64, 64),
            2,
        )
        .unwrap();
        p182_output(&format!("iso-{label}"), &file);
        let flat = encode_iso_gain_map_with_alpha(base, map, mask, opts).unwrap();
        assert!(decode_iso_gain_map(&file).unwrap().samples == bytes);
        assert!(
            decode_iso_hdr_rgba_with_threads(&file, 2)
                .unwrap()
                .rgba16_le
                == decode_iso_hdr_rgba(&flat).unwrap().rgba16_le
        );
    }
}

#[test]
fn p192_nested_alpha_and_three_channel_gain_have_separate_coordinates() {
    use crate::{PlanarImage, encode_lossless, encode_planar};
    use heif_core::{
        DerivedItem::{Coded, Grid, Identity},
        GridTransform::{Crop, Rotate},
        mux_derived_with_graphs,
    };

    // A 2x2 grid rotates its top and bottom halves by 180 degrees as
    // separate 2x1 grids. The outer identity crops a different aperture
    // on each layer. Generate the flat oracle directly from coordinates.
    let raster = |side: u32, origin: Option<(u32, u32)>, sample: fn(u32) -> Vec<u8>| {
        (0..side * side)
            .flat_map(|i| {
                let j = if let Some((x, y)) = origin {
                    (63 - (i / side + y) % 64) * 64 + 63 - (i % side + x) % 64
                } else {
                    i
                };
                sample(j)
            })
            .collect::<Vec<_>>()
    };
    let color = |i: u32| vec![(i % 128) as u8, (i * 17 % 128) as u8, (i / 97) as u8];
    let alpha = |i: u32| (2048 + (i * 317 % 2048) as u16).to_le_bytes().to_vec();
    let gain_rgb = |i: u32| vec![(i * 11) as u8, (i * 31) as u8, (i / 13) as u8];
    let mono = |width, bytes| {
        encode_planar(
            &PlanarImage {
                width,
                height: width,
                format: Format::I400p12,
                source_color: heif_pixels::ENCODE_COLOR,
                bytes,
            },
            EncodeMode::Lossless,
        )
        .unwrap()
    };
    let c = encode_lossless(&raster(64, None, color), 64, 64).unwrap();
    let a = mono(64, raster(64, None, alpha));
    let g = encode_lossless(&raster(64, None, gain_rgb), 64, 64).unwrap();
    let rgb = raster(120, Some((3, 5)), color);
    let mask = raster(120, Some((1, 7)), alpha);
    let texture = raster(80, Some((17, 11)), gain_rgb);
    let flat_c = encode_lossless(&rgb, 120, 120).unwrap();
    let flat_a = mono(120, mask.clone());
    let flat_g = encode_lossless(&texture, 80, 80).unwrap();
    let mut metadata = gain(&texture, 80, 80, false).metadata;
    metadata.channels = 3;
    metadata.gain_map_max = [1.0, 1.5, 2.0];
    metadata.use_base_colour_space = false;
    let alt = Nclx {
        primaries: 9,
        ..lossless().alternate
    };
    fn graph<'a>(
        leaf: &'a [u8],
        transforms: &'a [GridTransform],
    ) -> [heif_core::DerivedItem<'a>; 4] {
        [
            Identity {
                input: 2,
                transforms,
            },
            Grid {
                size: (128, 128),
                inputs: &[3, 3],
                transforms: &[],
            },
            Grid {
                size: (128, 64),
                inputs: &[4, 4],
                transforms: &[Rotate(2)],
            },
            Coded(leaf),
        ]
    }
    let base = graph(
        &c,
        &[Crop {
            left: 3,
            top: 5,
            width: 120,
            height: 120,
        }],
    );
    let opacity = graph(
        &a,
        &[Crop {
            left: 1,
            top: 7,
            width: 120,
            height: 120,
        }],
    );
    let map = graph(
        &g,
        &[Crop {
            left: 17,
            top: 11,
            width: 80,
            height: 80,
        }],
    );
    for prem in [false, true] {
        let file =
            mux_derived_with_graphs(&base, Some((&opacity, prem)), Some((&map, &metadata, alt)))
                .unwrap();
        let flat = mux_derived_with_graphs(
            &[Coded(&flat_c)],
            Some((&[Coded(&flat_a)], prem)),
            Some((&[Coded(&flat_g)], &metadata, alt)),
        )
        .unwrap();
        let result = crate::decode_planar_with_alpha(&file).unwrap();
        assert_eq!(result.alpha_bit_depth, 12);
        assert_eq!(result.premultiplied, prem);
        assert!(result.alpha == mask);
        assert!(crate::decode_iso_gain_map_rgb(&file).unwrap().rgb == texture);
        let expected = decode_iso_hdr_rgba(&flat).unwrap();
        for threads in [1, 4] {
            let actual = decode_iso_hdr_rgba_with_threads(&file, threads).unwrap();
            assert!(actual.rgba16_le == expected.rgba16_le);
        }
        if let Some(path) = std::env::var_os("HEIF_P19_GRID_OUTPUT") {
            let ext = if cfg!(heif_av1) { "avif" } else { "heic" };
            let root = std::path::Path::new(&path);
            std::fs::write(root.join(format!("gain-{prem}.{ext}")), file).unwrap();
            std::fs::write(root.join(format!("refgain-{prem}.{ext}")), flat).unwrap();
        }
    }
}
