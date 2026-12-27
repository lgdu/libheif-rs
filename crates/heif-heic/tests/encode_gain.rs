// SPDX-License-Identifier: LGPL-3.0-or-later
#![cfg(feature = "encode")]
use heif_core::{ImageIndex, IsoGainMapMetadata, Nclx};
use heif_heic::{
    EncodeError, EncodeMode, HdrImage, HdrPrimaries, HdrTransfer, IsoBase, IsoEncodeOptions,
    IsoGainInput, IsoHdrOptions, decode, decode_iso_gain_map, decode_iso_gain_map_rgb,
    decode_iso_hdr, decode_iso_hdr_with_options, decode_iso_hdr_with_threads, derive_iso_gain_map,
    encode_iso_gain_map, encode_iso_gain_map_with_tile_workers,
};

fn pair(w: u32, h: u32, low: [u8; 3], high: [u16; 3]) -> (Vec<u8>, HdrImage) {
    let n = (w * h) as usize;
    let pixel = high.map(u16::to_le_bytes);
    (
        low.repeat(n),
        HdrImage {
            width: w,
            height: h,
            headroom: 4.,
            rgb16_le: pixel.as_flattened().repeat(n),
        },
    )
}

fn sdr(rgb: &[u8], width: u32, height: u32) -> IsoBase<'_> {
    IsoBase::Sdr { width, height, rgb }
}

fn lossless() -> IsoEncodeOptions {
    IsoEncodeOptions {
        base: EncodeMode::Lossless,
        gain: EncodeMode::Lossless,
        ..Default::default()
    }
}

fn words(data: &[u8]) -> impl Iterator<Item = u16> + '_ {
    data.chunks_exact(2)
        .map(|v| u16::from_le_bytes([v[0], v[1]]))
}

fn check_gain(file: &[u8], map: IsoGainInput<'_>) {
    let index = ImageIndex::parse(file).unwrap();
    let item = index.iso_gain_map().unwrap().unwrap();
    // Arbitrary f64 gains are represented as 32-bit fractions on disk.
    let written = map.metadata.to_tmap().unwrap();
    assert_eq!(
        item.metadata,
        IsoGainMapMetadata::parse_tmap(&written).unwrap()
    );
    let (w, h, raw) = if map.metadata.channels == 1 {
        let plane = decode_iso_gain_map(file).unwrap();
        (plane.width, plane.height, plane.samples)
    } else {
        let plane = decode_iso_gain_map_rgb(file).unwrap();
        (plane.width, plane.height, plane.rgb)
    };
    assert_eq!((w, h), (map.width, map.height));
    assert_eq!(raw, map.samples);
}

#[test]
fn black_constant_colour_and_negative_gain_round_trip() {
    // Each block has the same ratio, so neither gain resampling nor
    // quantization of the end point should alter the requested rendition.
    for (w, h, channels, scale, low, high) in [
        (1, 1, 1, 1, [0; 3], [0; 3]),
        // Nearly zero negative and positive gains.
        (1, 1, 3, 1, [79; 3], [1281; 3]),
        (1, 1, 3, 1, [254; 3], [16238; 3]),
        (4, 8, 1, 4, [0; 3], [60000; 3]),
        (16, 10, 1, 2, [255; 3], [1024; 3]),
        (67, 65, 3, 1, [34, 240, 95], [61000, 512, 12345]),
        (8, 6, 3, 2, [0; 3], [0; 3]),
    ] {
        let (rgb, hdr) = pair(w, h, low, high);
        let map = derive_iso_gain_map(&rgb, &hdr, channels, scale).unwrap();
        assert_eq!((map.width, map.height), (w / scale, h / scale));
        let m = map.metadata;
        assert_eq!(m.channels, channels);
        assert_eq!((m.base_hdr_headroom, m.alternate_hdr_headroom), (0., 2.));
        if low == [0; 3] && high == [0; 3] {
            assert_eq!(m.gain_map_min, [0.; 3]);
            assert_eq!(m.gain_map_max, [0.; 3]);
            assert!(map.samples.iter().all(|v| *v == 0));
        }
        if low == [255; 3] {
            assert!(m.gain_map_min[0] < 0.);
            assert_eq!(m.gain_map_max, [0.; 3]);
        }
        let file = encode_iso_gain_map(sdr(&rgb, w, h), map.as_input(), lossless()).unwrap();
        let primary = decode(&file).unwrap();
        assert_eq!((primary.width, primary.height), (w, h));
        assert_eq!(primary.rgb, rgb);
        check_gain(&file, map.as_input());
        let full = decode_iso_hdr(&file).unwrap();
        assert_eq!((full.width, full.height, full.headroom), (w, h, 4.));
        assert_eq!(full.rgb16_le.len(), hdr.rgb16_le.len());
        for (got, want) in words(&full.rgb16_le).zip(words(&hdr.rgb16_le)) {
            assert!(got.abs_diff(want) <= 1, "{w}x{h}: {got} != {want}");
        }
    }
}

#[test]
fn derived_gains_follow_linear_block_means_and_independent_channels() {
    // In each of the three 2×2 blocks use a different scene-linear red,
    // green and blue. A ratio of means differs from a mean of log ratios.
    let mut rgb = Vec::new();
    let mut bytes = Vec::new();
    for y in 0..2 {
        for x in 0..6 {
            rgb.extend([if (x + y) % 2 == 0 { 0 } else { 255 }, 255, 0]);
            let red = [2048u16, 8192, 16384][x / 2];
            for code in [red, 8192, 4096] {
                bytes.extend(code.to_le_bytes());
            }
        }
    }
    let hdr = HdrImage {
        width: 6,
        height: 2,
        headroom: 4.,
        rgb16_le: bytes,
    };
    for channels in [1, 3] {
        let map = derive_iso_gain_map(&rgb, &hdr, channels, 2).unwrap();
        let m = map.metadata;
        assert_eq!((map.width, map.height), (3, 1));
        assert_eq!(m.gamma, [1.; 3]);
        assert_eq!(m.base_offset, [1. / 64.; 3]);
        assert_eq!(m.alternate_offset, m.base_offset);
        for (block, red) in [2048., 8192., 16384.].into_iter().enumerate() {
            let low = [0.5, 1., 0.];
            let high = [red, 8192., 4096.].map(|n| 4. * n / 65535.);
            for c in 0..channels as usize {
                let value = |p: [f64; 3]| {
                    if channels == 1 {
                        0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2]
                    } else {
                        p[c]
                    }
                };
                let expected = ((value(high) + 1. / 64.) / (value(low) + 1. / 64.)).log2();
                let span = m.gain_map_max[c] - m.gain_map_min[c];
                let code = map.samples[block * channels as usize + c];
                let observed = m.gain_map_min[c] + f64::from(code) * span / 255.;
                assert!((observed - expected).abs() <= span / 510. + 1e-9);
            }
        }
        let file = encode_iso_gain_map(sdr(&rgb, 6, 2), map.as_input(), lossless()).unwrap();
        check_gain(&file, map.as_input());
    }
}

#[test]
fn multiple_tiles_and_fractional_rgb_gain_preserve_raster_order() {
    let (w, h) = (192, 192);
    let rgb: Vec<u8> = (0..w * h * 3)
        .map(|i| ((i * 53 + i / 37) % 256) as u8)
        .collect();
    let gain: Vec<u8> = (0..128 * 128 * 3)
        .map(|i| ((i * 101 + i / 23) % 256) as u8)
        .collect();
    let map = IsoGainInput {
        width: 128,
        height: 128,
        samples: &gain,
        metadata: IsoGainMapMetadata {
            channels: 3,
            base_hdr_headroom: 0.,
            alternate_hdr_headroom: 2.,
            use_base_colour_space: false,
            gain_map_min: [-1., 0., -0.5],
            gain_map_max: [2., 1.5, 1.25],
            gamma: [1., 1.5, 0.75],
            base_offset: [0., 0.01, 0.02],
            alternate_offset: [0.01, 0., 0.03],
        },
    };
    let options = IsoEncodeOptions {
        tile_size: Some((64, 96)),
        threads: 2,
        alternate: Nclx {
            primaries: 9,
            transfer: 16,
            matrix: 9,
            full_range: false,
        },
        ..lossless()
    };
    let file = encode_iso_gain_map(sdr(&rgb, w, h), map, options).unwrap();
    let index = ImageIndex::parse(&file).unwrap();
    let grid = index.grid().unwrap();
    assert_eq!((grid.columns, grid.rows), (3, 2));
    assert_eq!(
        index.iso_gain_map().unwrap().unwrap().alternate_color,
        Some(options.alternate)
    );
    assert_eq!(decode(&file).unwrap().rgb, rgb);
    check_gain(&file, map);
    let serial = decode_iso_hdr(&file).unwrap();
    let parallel = decode_iso_hdr_with_threads(&file, 4).unwrap();
    assert_eq!(serial.rgb16_le, parallel.rgb16_le);
}

#[test]
fn lossy_odd_dimensions_and_separate_base_gain_modes() {
    let (w, h) = (129, 87);
    let rgb: Vec<u8> = (0..w * h)
        .flat_map(|i| [((i % w) * 255 / (w - 1)) as u8; 3])
        .collect();
    for channels in [1, 3] {
        let gain: Vec<u8> = (0..w * h)
            .flat_map(|i| std::iter::repeat_n(((i / w) * 255 / (h - 1)) as u8, channels))
            .collect();
        let map = IsoGainInput {
            width: w,
            height: h,
            samples: &gain,
            metadata: IsoGainMapMetadata {
                channels: channels as u8,
                base_hdr_headroom: 0.,
                alternate_hdr_headroom: 1.,
                use_base_colour_space: true,
                gain_map_min: [0.; 3],
                gain_map_max: [1.; 3],
                gamma: [1.; 3],
                base_offset: [0.; 3],
                alternate_offset: [0.; 3],
            },
        };
        let quality = EncodeMode::Lossy(90);
        for (base_mode, gain_mode) in [
            (quality, quality),
            (quality, EncodeMode::Lossless),
            (EncodeMode::Lossless, quality),
        ] {
            let options = IsoEncodeOptions {
                base: base_mode,
                gain: gain_mode,
                ..Default::default()
            };
            let file = encode_iso_gain_map(sdr(&rgb, w, h), map, options).unwrap();
            let base = decode(&file).unwrap();
            assert_eq!((base.width, base.height), (w, h));
            let decoded = if channels == 1 {
                decode_iso_gain_map(&file).unwrap().samples
            } else {
                decode_iso_gain_map_rgb(&file).unwrap().rgb
            };
            for (a, b, mode) in [(&base.rgb, &rgb, base_mode), (&decoded, &gain, gain_mode)] {
                assert_eq!(a.len(), b.len());
                if mode == EncodeMode::Lossless {
                    assert_eq!(a, b);
                }
                let total: usize = a.iter().zip(b).map(|(&x, &y)| x.abs_diff(y) as usize).sum();
                assert!(total <= a.len() * 3, "excessive error on neutral gradient");
            }
            let full = decode_iso_hdr(&file).unwrap();
            assert_eq!((full.width, full.height, full.headroom), (w, h, 2.));
        }
    }
}

#[test]
fn pq_and_hlg_reverse_gain_at_both_headrooms() {
    let (w, h) = (128, 96);
    let (_, hdr) = pair(w, h, [0; 3], [8192; 3]);
    for (transfer, code) in [(HdrTransfer::Pq, 16), (HdrTransfer::Hlg, 18)] {
        let base = IsoBase::Hdr {
            image: &hdr,
            source: HdrPrimaries::Bt2020,
            transfer,
        };
        for channels in [1u8, 3] {
            let samples = vec![255; (w * h / 4) as usize * usize::from(channels)];
            let map = IsoGainInput {
                width: w / 2,
                height: h / 2,
                samples: &samples,
                metadata: IsoGainMapMetadata {
                    channels,
                    base_hdr_headroom: 2.,
                    alternate_hdr_headroom: 0.,
                    use_base_colour_space: true,
                    gain_map_min: [0.; 3],
                    gain_map_max: [1.; 3],
                    gamma: [1.; 3],
                    base_offset: [0.; 3],
                    alternate_offset: [0.; 3],
                },
            };
            let options = IsoEncodeOptions {
                alternate: Nclx {
                    primaries: 1,
                    transfer: 13,
                    matrix: 6,
                    full_range: true,
                },
                ..lossless()
            };
            let file = encode_iso_gain_map(base, map, options).unwrap();
            let index = ImageIndex::parse(&file).unwrap();
            let grid = index.grid().unwrap();
            assert_eq!(
                grid.color,
                Some(Nclx {
                    primaries: 9,
                    transfer: code,
                    matrix: 9,
                    full_range: false
                })
            );
            assert_eq!(grid.pixel_depths, Some([10; 3].as_slice()));
            assert_eq!(
                index.iso_gain_map().unwrap().unwrap().alternate_color,
                Some(options.alternate)
            );
            check_gain(&file, map);
            let high = decode_iso_hdr_with_options(
                &file,
                IsoHdrOptions {
                    display_headroom_stops: Some(2.),
                    ..Default::default()
                },
            )
            .unwrap();
            let low = decode_iso_hdr(&file).unwrap();
            assert_eq!((high.headroom, low.headroom), (4., 1.));
            // One stop of reverse gain halves absolute linear values.
            // Normalizing by the output headroom doubles the stored code.
            for (a, b) in words(&high.rgb16_le).zip(words(&low.rgb16_le)) {
                assert!(a.abs_diff(8192) < 180);
                assert!((2 * a).abs_diff(b) <= 2);
            }
        }
    }
}

#[test]
fn invalid_rendition_pairs_and_gain_inputs_fail() {
    let (rgb, mut hdr) = pair(8, 8, [127; 3], [12345; 3]);
    let map = derive_iso_gain_map(&rgb, &hdr, 1, 2).unwrap();
    for (c, s) in [(2, 1), (3, 0), (4, 2), (1, 3), (1, 16)] {
        assert!(derive_iso_gain_map(&rgb, &hdr, c, s).is_err());
    }
    assert!(derive_iso_gain_map(&rgb[1..], &hdr, 1, 1).is_err());
    for bad in [0., 1., -2., f32::NAN, 129.] {
        hdr.headroom = bad;
        assert!(derive_iso_gain_map(&rgb, &hdr, 3, 1).is_err());
    }
    hdr.headroom = 4.;
    hdr.rgb16_le.pop();
    assert!(derive_iso_gain_map(&rgb, &hdr, 1, 1).is_err());

    let valid = sdr(&rgb, 8, 8);
    let good = map.as_input();
    let opts = lossless();
    let check = |base, map, options| assert!(encode_iso_gain_map(base, map, options).is_err());
    // A one-tile grid can now consist entirely of a visible edge.
    let edge = encode_iso_gain_map(
        valid,
        good,
        IsoEncodeOptions {
            tile_size: Some((64, 64)),
            ..opts
        },
    )
    .unwrap();
    assert_eq!(decode_iso_gain_map(&edge).unwrap().samples, good.samples);
    check(sdr(&rgb[1..], 8, 8), good, opts);
    check(sdr(&[], 0, 0), good, opts);
    check(sdr(&[], u32::MAX, 1), good, opts);
    check(
        valid,
        IsoGainInput {
            samples: &good.samples[1..],
            ..good
        },
        opts,
    );
    check(
        valid,
        IsoGainInput {
            width: 8,
            height: 2,
            ..good
        },
        opts,
    );
    check(valid, IsoGainInput { width: 0, ..good }, opts);
    for metadata in [
        IsoGainMapMetadata {
            channels: 0,
            ..good.metadata
        },
        IsoGainMapMetadata {
            gamma: [0.; 3],
            ..good.metadata
        },
        IsoGainMapMetadata {
            gain_map_max: [33.; 3],
            ..good.metadata
        },
        IsoGainMapMetadata {
            alternate_hdr_headroom: 0.,
            ..good.metadata
        },
        IsoGainMapMetadata {
            base_hdr_headroom: 3.,
            ..good.metadata
        },
    ] {
        check(valid, IsoGainInput { metadata, ..good }, opts);
    }
    for bad in [
        IsoEncodeOptions { threads: 0, ..opts },
        IsoEncodeOptions {
            threads: 65,
            ..opts
        },
        IsoEncodeOptions {
            gain: EncodeMode::Lossy(101),
            ..opts
        },
        IsoEncodeOptions {
            base: EncodeMode::Lossy(101),
            ..opts
        },
        IsoEncodeOptions {
            tile_size: Some((31, 64)),
            ..opts
        },
        IsoEncodeOptions {
            tile_size: Some((64, 63)),
            ..opts
        },
        IsoEncodeOptions {
            alternate: Nclx {
                primaries: 0,
                ..opts.alternate
            },
            ..opts
        },
    ] {
        check(valid, good, bad);
    }
    let bad = IsoBase::Hdr {
        image: &hdr,
        source: HdrPrimaries::Bt2020,
        transfer: HdrTransfer::Hlg,
    };
    let reverse = IsoGainInput {
        metadata: IsoGainMapMetadata {
            base_hdr_headroom: 2.,
            alternate_hdr_headroom: 0.,
            ..good.metadata
        },
        ..good
    };
    check(bad, good, opts);
    check(bad, reverse, opts);
}

#[test]
fn tile_concurrency_keeps_raster_order_and_default_bitstream() {
    let (w, h) = (192, 192);
    let (mut rgb, hdr) = pair(w, h, [0; 3], [8192, 16384, 32768]);
    for (i, byte) in rgb.iter_mut().enumerate() {
        *byte = ((i * 19 + i / 31 + i / 257) % 256) as u8;
    }
    let base = sdr(&rgb, w, h);
    let gain = derive_iso_gain_map(&rgb, &hdr, 3, 2).unwrap();
    let opts = IsoEncodeOptions {
        tile_size: Some((64, 64)),
        ..lossless()
    };
    let serial = encode_iso_gain_map(base, gain.as_input(), opts).unwrap();
    let implicit = encode_iso_gain_map_with_tile_workers(base, gain.as_input(), opts, 1).unwrap();
    assert_eq!(implicit, serial);
    for (tile_size, threads, tile_workers) in [
        // Nine independent tiles, including a partially populated final wave.
        ((64, 64), 2, 2),
        ((64, 64), 4, 3),
        ((64, 64), 4, 4),
        // Single-column tiles can borrow their contiguous input directly.
        ((192, 64), 4, 4),
        ((64, 96), 5, 2),
    ] {
        let file = encode_iso_gain_map_with_tile_workers(
            base,
            gain.as_input(),
            IsoEncodeOptions {
                tile_size: Some(tile_size),
                threads,
                ..opts
            },
            tile_workers,
        )
        .unwrap();
        let index = ImageIndex::parse(&file).unwrap();
        let grid = index.grid().unwrap();
        assert_eq!(
            (grid.columns, grid.rows),
            (w / tile_size.0, h / tile_size.1)
        );
        assert_eq!(decode(&file).unwrap().rgb, rgb);
        check_gain(&file, gain.as_input());
    }
}

#[test]
fn lossy_uses_whole_budget_for_a_single_tile_and_gain() {
    let (w, h) = (128, 96);
    let (rgb, hdr) = pair(w, h, [137; 3], [17000; 3]);
    let base = sdr(&rgb, w, h);
    let gain = derive_iso_gain_map(&rgb, &hdr, 1, 2).unwrap();
    let opts = IsoEncodeOptions {
        threads: 2,
        gain: EncodeMode::Lossy(90),
        ..Default::default()
    };
    let encode = |tile_size, tile_workers| {
        encode_iso_gain_map_with_tile_workers(
            base,
            gain.as_input(),
            IsoEncodeOptions { tile_size, ..opts },
            tile_workers,
        )
        .unwrap()
    };
    let whole = encode(None, 1);
    assert_eq!(whole, encode(None, 2));
    assert_eq!(whole, encode(Some((w, h)), 2));
    assert!(
        decode(&whole)
            .unwrap()
            .rgb
            .iter()
            .all(|&v| v.abs_diff(137) <= 4)
    );
    assert!(
        decode_iso_gain_map(&whole)
            .unwrap()
            .samples
            .iter()
            .zip(&gain.samples)
            .all(|(&a, &b)| a.abs_diff(b) <= 4)
    );
    assert_eq!(decode_iso_hdr(&whole).unwrap().headroom, 4.);
}

#[test]
fn rejects_invalid_worker_budgets_and_parallel_hdr_tiles() {
    let (rgb, hdr) = pair(128, 64, [100; 3], [32768; 3]);
    let map = derive_iso_gain_map(&rgb, &hdr, 1, 2).unwrap();
    for (threads, tile_workers) in [(1, 0), (1, 2), (2, 4), (5, 5), (8, 8), (65, 1)] {
        let result = encode_iso_gain_map_with_tile_workers(
            sdr(&rgb, 128, 64),
            map.as_input(),
            IsoEncodeOptions {
                threads,
                tile_size: Some((64, 64)),
                ..lossless()
            },
            tile_workers,
        );
        assert!(matches!(result, Err(EncodeError::Invalid(_))));
    }
    let mut reverse = map.as_input();
    reverse.metadata.base_hdr_headroom = 2.;
    reverse.metadata.alternate_hdr_headroom = 0.;
    for tile_workers in [2, 4] {
        let result = encode_iso_gain_map_with_tile_workers(
            IsoBase::Hdr {
                image: &hdr,
                source: HdrPrimaries::Bt2020,
                transfer: HdrTransfer::Pq,
            },
            reverse,
            IsoEncodeOptions {
                threads: 2,
                ..lossless()
            },
            tile_workers,
        );
        assert!(matches!(result, Err(EncodeError::Invalid(_))));
    }
}

#[test]
fn strided_lossy_tiles_match_separately_packed_rgb() {
    use heif_core::PrimaryItem;
    use heif_heic::encode;
    // Unaligned row starts, rightmost column, final row, and more tiles
    // than producers. Compare HEVC payloads rather than just dimensions.
    let (tw, th) = (66, 70);
    let (w, h) = (3 * tw, 2 * th);
    let (mut rgb, hdr) = pair(w, h, [0; 3], [16384; 3]);
    for (i, v) in rgb.iter_mut().enumerate() {
        *v = ((i * 5 + i / 17 + i / 634) % 256) as u8;
    }
    let gain = derive_iso_gain_map(&rgb, &hdr, 1, 2).unwrap();
    let opts = IsoEncodeOptions {
        tile_size: Some((tw, th)),
        threads: 2,
        ..Default::default()
    };
    let file =
        encode_iso_gain_map_with_tile_workers(sdr(&rgb, w, h), gain.as_input(), opts, 2).unwrap();
    let grid = ImageIndex::parse(&file).unwrap().grid().unwrap();
    assert_eq!(grid.tiles.len(), 6);
    for (i, tile) in grid.tiles.iter().enumerate() {
        let mut packed = Vec::new();
        for y in 0..th as usize {
            let start = ((i / 3 * th as usize + y) * w as usize + i % 3 * tw as usize) * 3;
            packed.extend_from_slice(&rgb[start..start + 3 * tw as usize]);
        }
        let reference = encode(&packed, tw, th, 90).unwrap();
        let item = PrimaryItem::parse(&reference).unwrap();
        assert_eq!(tile.hevc_config, item.hevc_config);
        assert_eq!(tile.data, item.data);
    }
    check_gain(&file, gain.as_input());
}
