// SPDX-License-Identifier: LGPL-3.0-or-later
#![cfg(feature = "encode")]
use heif_avif::{
    EncodeMode, HdrImage, HdrPrimaries, HdrTransfer, IsoBase, IsoEncodeOptions, IsoGainInput,
    IsoHdrOptions, decode, decode_iso_gain_map, decode_iso_gain_map_rgb, decode_iso_hdr,
    decode_iso_hdr_with_options, decode_iso_hdr_with_threads, derive_iso_gain_map,
    encode_iso_gain_map, encode_iso_gain_map_with_tile_workers,
};
use heif_core::{ImageIndex, IsoGainMapMetadata, Nclx};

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
fn strided_lossy_tiles_match_separately_packed_rgb() {
    use heif_avif::encode;
    use heif_core::PrimaryItem;
    // Unaligned row starts, rightmost column, final row, and more tiles
    // than producers. Compare AV1 payloads rather than just dimensions.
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
        assert_eq!(tile.av1_config, item.av1_config);
        assert_eq!(tile.data, item.data);
    }
    check_gain(&file, gain.as_input());
}

#[test]
fn coded_primary_and_one_tile_grid_have_the_same_display_pixels() {
    let (w, h) = (128, 96);
    let (rgb, hdr) = pair(w, h, [113, 145, 102], [1899, 2199, 3800]);
    let gain = derive_iso_gain_map(&rgb, &hdr, 3, 2).unwrap();
    let encode = |tile_size| {
        encode_iso_gain_map(
            sdr(&rgb, w, h),
            gain.as_input(),
            IsoEncodeOptions {
                tile_size,
                ..lossless()
            },
        )
        .unwrap()
    };
    let single = encode(None);
    let tiled = encode(Some((w, h)));
    for (data, kind) in [(&single, b"av01"), (&tiled, b"grid")] {
        let idx = ImageIndex::parse(data).unwrap();
        assert_eq!(&idx.item(idx.primary_id()).unwrap().kind, kind);
        assert_eq!(
            heif_avif::decode_item(data, idx.primary_id()).unwrap().rgb,
            rgb
        );
        assert!(decode_iso_gain_map(data).is_err());
        assert!(decode_iso_hdr_with_threads(data, 0).is_err());
        assert!(decode_iso_hdr_with_threads(data, 65).is_err());
        assert!(decode_iso_hdr(&data[..data.len() - 1]).is_err());
    }
    assert_eq!(
        decode_iso_hdr(&single).unwrap().rgb16_le,
        decode_iso_hdr(&tiled).unwrap().rgb16_le
    );
}

#[test]
fn rejects_invalid_gain_samples_and_geometry() {
    let (rgb, hdr) = pair(128, 128, [10; 3], [4096; 3]);
    let gain = derive_iso_gain_map(&rgb, &hdr, 1, 2).unwrap();
    let base = sdr(&rgb, 128, 128);
    let input = gain.as_input();
    let opts = lossless();
    for bad in [
        IsoGainInput {
            samples: &input.samples[1..],
            ..input
        },
        IsoGainInput { width: 0, ..input },
        IsoGainInput {
            metadata: IsoGainMapMetadata {
                channels: 3,
                ..input.metadata
            },
            ..input
        },
        IsoGainInput {
            metadata: IsoGainMapMetadata {
                base_hdr_headroom: 1.,
                ..input.metadata
            },
            ..input
        },
    ] {
        assert!(encode_iso_gain_map(base, bad, opts).is_err());
    }
    for tile_size in [(32, 64), (65, 128), (64, 0)] {
        assert!(
            encode_iso_gain_map(
                base,
                input,
                IsoEncodeOptions {
                    tile_size: Some(tile_size),
                    ..opts
                }
            )
            .is_err()
        );
    }
    assert!(encode_iso_gain_map_with_tile_workers(base, input, opts, 2).is_err());
    let plain = heif_avif::encode_lossless(&rgb, 128, 128).unwrap();
    assert!(decode_iso_hdr(&plain).is_err());
}

#[test]
fn pq_and_hlg_reverse_gain_at_both_headrooms() {
    let (w, h) = (130, 98);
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
            let grid = index.iso_primary_grid().unwrap();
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
fn larger_colour_map_samples_four_neighbours_in_encoded_space() {
    // Each 2x2 group alternates high and low encoded values. At every
    // output centre the bilinear sample must be exactly 128, even where
    // the projected footprint crosses the internal band boundary.
    let (w, h) = (128, 192);
    let (rgb, hdr) = pair(w, h, [98, 145, 75], [1899, 2199, 3800]);
    let gain = derive_iso_gain_map(&rgb, &hdr, 3, 1).unwrap();
    let mut m = gain.metadata;
    m.gain_map_min = [0.; 3];
    m.gain_map_max = [1., 1.5, 2.];
    let texture: Vec<_> = (0..2 * h)
        .flat_map(|y| (0..2 * w).flat_map(move |x| [if (x + y) % 2 == 0 { 1u8 } else { 255 }; 3]))
        .collect();
    let constant = vec![128; (w * h * 3) as usize];
    let encode = |width, height, samples| {
        encode_iso_gain_map(
            sdr(&rgb, w, h),
            IsoGainInput {
                width,
                height,
                samples,
                metadata: m,
            },
            IsoEncodeOptions {
                tile_size: Some((64, 96)),
                ..lossless()
            },
        )
    };
    let reference = decode_iso_hdr(&encode(w, h, &constant).unwrap()).unwrap();
    let data = encode(2 * w, 2 * h, &texture).unwrap();
    assert_eq!(decode_iso_gain_map_rgb(&data).unwrap().rgb, texture);
    let actual = decode_iso_hdr_with_threads(&data, 4).unwrap();
    assert!(
        words(&reference.rgb16_le)
            .zip(words(&actual.rgb16_le))
            .all(|(a, b)| a.abs_diff(b) <= 1)
    );
    assert!(encode(3 * w, 3 * h, &vec![128; (27 * w * h) as usize]).is_err());
}

// Build a decoder fixture using real lossless AV1 packets. The production
// pair writer accepts only eight-bit SDR inputs, so declare temporary
// eight-bit colour records, then restore the shared av1C and pixi to the
// actual depth of the coded images. The mono gain has separate records.
fn wide_pair(mono: bool, divisor: u32) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    use heif_avif::{Format, PlanarImage, WideFormat, decode_wide, encode_planar};
    use heif_core::{PrimaryItem, SingleImage, mux_iso_gain_map};
    let sdr = Nclx {
        primaries: 1,
        transfer: 13,
        matrix: 6,
        full_range: true,
    };
    let color = |width: u32, height: u32, seed: usize| {
        let n = (width * height) as usize;
        let bytes = (0..3 * n)
            .flat_map(|i| {
                let v = if i < n {
                    (i * seed) % 1024
                } else {
                    512 + i % 31 - 15
                };
                (v as u16).to_le_bytes()
            })
            .collect();
        let actual = encode_planar(
            &PlanarImage {
                width,
                height,
                format: Format::I444p10,
                source_color: sdr,
                bytes,
            },
            EncodeMode::Lossless,
        )
        .unwrap();
        let wide = decode_wide(&actual, WideFormat::RgbLe).unwrap();
        let item = PrimaryItem::parse(&actual).unwrap();
        let mut config = [0; 4];
        config.copy_from_slice(item.av1_config.unwrap());
        config[2] &= !0x40;
        let input = SingleImage::Avif {
            config,
            packet: &item.data,
        }
        .mux_planar(width, height, 8, 3)
        .unwrap();
        (input, wide.bytes)
    };
    let (w, h) = (66, 34);
    let (base, b) = color(w, h, 29);
    let (gain, g) = if mono {
        let samples = vec![127; (w * h) as usize];
        let encoded = encode_planar(
            &PlanarImage {
                width: w,
                height: h,
                format: Format::I400,
                source_color: sdr,
                bytes: samples.clone(),
            },
            EncodeMode::Lossless,
        )
        .unwrap();
        (encoded, samples)
    } else {
        color(w / divisor, h / divisor, 17)
    };
    let m = IsoGainMapMetadata {
        base_hdr_headroom: 0.,
        alternate_hdr_headroom: 2.,
        use_base_colour_space: true,
        channels: if mono { 1 } else { 3 },
        gain_map_min: [0.; 3],
        gain_map_max: if mono { [1.; 3] } else { [2., 1., 0.5] },
        gamma: [1.; 3],
        base_offset: [0.; 3],
        alternate_offset: [0.; 3],
    };
    let mut file = mux_iso_gain_map(
        &base,
        &gain,
        &m,
        Nclx {
            transfer: 16,
            ..sdr
        },
    )
    .unwrap();
    let at = |data: &[u8], kind: &[u8]| data.windows(4).position(|p| p == kind).unwrap() + 4;
    let config = at(&file, b"av1C");
    file[config + 2] |= 0x40;
    let pixi = at(&file, b"pixi");
    file[pixi + 5..pixi + 8].fill(10);
    (file, b, g)
}

#[test]
fn ten_bit_sdr_and_rgb_gain_preserve_low_bits_in_linear_composition() {
    use heif_avif::decode_iso_gain_map_rgb10_with_threads;
    let (file, base, gain) = wide_pair(false, 1);
    let map = decode_iso_gain_map_rgb10_with_threads(&file, 2).unwrap();
    assert_eq!((map.width, map.height, map.headroom), (66, 34, 4.));
    assert_eq!(map.rgb10_le, gain);
    assert!(words(&gain).any(|v| v > 255 && v & 3 == 1));
    assert!(decode_iso_gain_map_rgb(&file).is_err());
    for threads in [0, 65] {
        assert!(decode_iso_gain_map_rgb10_with_threads(&file, threads).is_err());
    }
    for stops in [0., 1., 2.] {
        let out = decode_iso_hdr_with_options(
            &file,
            IsoHdrOptions {
                threads: 2,
                display_headroom_stops: Some(stops),
                ..Default::default()
            },
        )
        .unwrap();
        for (i, ((code, sample), got)) in words(&base)
            .zip(words(&gain))
            .zip(words(&out.rgb16_le))
            .enumerate()
        {
            let x = f64::from(code) / 1023.;
            let linear = if x <= 0.04045 {
                x / 12.92
            } else {
                ((x + 0.055) / 1.055).powf(2.4)
            };
            let log_gain = [2., 1., 0.5][i % 3] * f64::from(sample) / 1023.;
            let expected =
                (linear * (log_gain * stops / 2.).exp2() * 65535. / stops.exp2()).round() as u16;
            assert_eq!(got, expected, "channel {i}, stops {stops}");
        }
    }
}

#[test]
fn ten_bit_sdr_with_mono_gain_keeps_its_precision() {
    let (file, base, gain) = wide_pair(true, 1);
    assert_eq!(decode_iso_gain_map(&file).unwrap().samples, gain);
    assert!(heif_avif::decode_iso_gain_map_rgb10_with_threads(&file, 1).is_err());
    let out = decode_iso_hdr(&file).unwrap();
    for (code, got) in words(&base).zip(words(&out.rgb16_le)) {
        let x = f64::from(code) / 1023.;
        let linear = if x <= 0.04045 {
            x / 12.92
        } else {
            ((x + 0.055) / 1.055).powf(2.4)
        };
        let expected = (linear * (127f64 / 255.).exp2() * 65535. / 4.).round() as u16;
        assert_eq!(got, expected);
    }
}

#[test]
fn half_size_rgb10_gain_preserves_low_bits_through_interpolation() {
    let (file, base, gain) = wide_pair(false, 2);
    let map = heif_avif::decode_iso_gain_map_rgb10_with_threads(&file, 2).unwrap();
    assert_eq!((map.width, map.height), (33, 17));
    assert_eq!(map.rgb10_le, gain);
    let codes = words(&gain).map(f64::from).collect::<Vec<_>>();
    let output = decode_iso_hdr(&file).unwrap();
    for (i, (base, actual)) in words(&base).zip(words(&output.rgb16_le)).enumerate() {
        let c = i % 3;
        let u = ((i / 3 % 66) as f64 * 0.5 - 0.25).clamp(0., 32.);
        let v = ((i / (3 * 66)) as f64 * 0.5 - 0.25).clamp(0., 16.);
        let x = u as usize;
        let y = v as usize;
        let row = |j| {
            let sample = |k: usize| codes[(j * 33 + k) * 3 + c];
            sample(x) * (1. - u.fract()) + sample((x + 1).min(32)) * u.fract()
        };
        let sample = row(y) * (1. - v.fract()) + row((y + 1).min(16)) * v.fract();
        let s = f64::from(base) / 1023.;
        let l = if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        };
        let factor = ([2., 1., 0.5][c] * sample / 1023.).exp2();
        let expected = (l * factor * 65535. / 4.).round() as u16;
        assert_eq!(actual, expected, "sample {i}");
    }
}
