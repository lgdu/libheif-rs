// SPDX-License-Identifier: LGPL-3.0-or-later
#![cfg(feature = "encode")]
use heif_avif::{
    EncodeError, EncodeMode, Format, PlanarImage, decode, decode_planar, encode, encode_lossless,
    encode_lossless_with_threads, encode_planar, encode_planar_with_threads, encode_with_threads,
};
use heif_core::{FileType, Nclx, PrimaryItem};
use std::borrow::Cow;

#[test]
fn complete_avif_and_odd_size_round_trip() {
    for (w, h) in [(1, 1), (5, 3), (31, 32), (32, 31), (64, 64), (129, 97)] {
        let rgb: Vec<_> = (0..3 * w * h)
            .map(|i| ((i * 23 + i / 7) % 256) as u8)
            .collect();
        let file = encode(&rgb, w, h, 80).unwrap();
        drop(rgb);
        assert_eq!(FileType::parse(&file).unwrap().major_brand, *b"avif");
        let item = PrimaryItem::parse(&file).unwrap();
        assert_eq!((item.width, item.height), (w, h));
        assert_eq!(item.kind, *b"av01");
        assert!(matches!(item.data, Cow::Borrowed(_)));
        assert_eq!(item.pixel_depths, Some([8, 8, 8].as_slice()));
        assert_eq!(item.av1_config.unwrap(), &[0x81, 0, 0x0c, 0]);
        assert_eq!(item.color, None); // original RGB8 path keeps NCLX in the bitstream
        assert!(!item.has_transform && !item.has_auxiliary);
        let image = decode(&file).unwrap();
        assert_eq!((image.width, image.height), (w, h));
        assert_eq!(image.rgb.len(), (3 * w * h) as usize);
        assert_eq!(
            image.source_color,
            Nclx {
                primaries: 1,
                transfer: 13,
                matrix: 6,
                full_range: true
            }
        );
    }
}

const YUV: Nclx = Nclx {
    primaries: 1,
    transfer: 13,
    matrix: 6,
    full_range: true,
};

// AV1 configuration for the small reference images (level 2.0).
const PLANAR_CASES: [(Format, [u8; 4]); 12] = [
    (Format::I400, [0x81, 0, 0x1c, 0]),
    (Format::I400p10, [0x81, 0, 0x5c, 0]),
    (Format::I400p12, [0x81, 0x40, 0x7c, 0]),
    (Format::I420, [0x81, 0, 0x0c, 0]),
    (Format::I420p10, [0x81, 0, 0x4c, 0]),
    (Format::I420p12, [0x81, 0x40, 0x6c, 0]),
    (Format::I422, [0x81, 0x40, 0x0a, 0]),
    (Format::I422p10, [0x81, 0x40, 0x4a, 0]),
    (Format::I422p12, [0x81, 0x40, 0x6a, 0]),
    (Format::I444, [0x81, 0x20, 0x02, 0]),
    (Format::I444p10, [0x81, 0x20, 0x42, 0]),
    (Format::I444p12, [0x81, 0x40, 0x62, 0]),
];

fn planar(width: u32, height: u32, format: Format) -> PlanarImage {
    let chroma = match format {
        Format::I400 | Format::I400p10 | Format::I400p12 => 0,
        Format::I420 | Format::I420p10 | Format::I420p12 => width.div_ceil(2) * height.div_ceil(2),
        Format::I422 | Format::I422p10 | Format::I422p12 => width.div_ceil(2) * height,
        Format::I444 | Format::I444p10 | Format::I444p12 => width * height,
    };
    let samples = width * height + 2 * chroma;
    let mut bytes = Vec::new();
    for i in 0..samples {
        // Include full-scale values and nonzero low bits in each plane.
        let levels = 1 << format.bit_depth().max(10);
        let value = (levels - 1 - (i * 73 + i / 5) % levels) as u16;
        if format.bit_depth() > 8 {
            bytes.extend_from_slice(&value.to_le_bytes());
        } else {
            bytes.push((value >> 2) as u8);
        }
    }
    PlanarImage {
        width,
        height,
        format,
        source_color: YUV,
        bytes,
    }
}

#[test]
fn lossless_12bit_preserves_every_code_value() {
    for (format, _) in PLANAR_CASES {
        if format.bit_depth() != 12 {
            continue;
        }
        let mut image = planar(64, 64, format);
        for (sample, value) in image.bytes.chunks_exact_mut(2).zip((0..4096u16).cycle()) {
            sample.copy_from_slice(&value.to_le_bytes());
        }
        let file = encode_planar(&image, EncodeMode::Lossless).unwrap();
        let decoded = decode_planar(&file).unwrap();
        assert_eq!(decoded.format, format);
        assert_eq!(decoded.bytes, image.bytes);
    }
}

#[test]
fn native_lossless_preserves_every_sample_and_layout() {
    for (w, h) in [(1, 1), (5, 3), (31, 32), (32, 31), (64, 64), (129, 97)] {
        for (format, config) in PLANAR_CASES {
            let image = planar(w, h, format);
            let original = image.bytes.clone();
            let file = encode_planar(&image, EncodeMode::Lossless).unwrap();
            assert_eq!(image.bytes, original);
            let ty = FileType::parse(&file).unwrap();
            assert!(ty.compatible_brands().eq([*b"mif1", *b"avif", *b"miaf"]));
            let item = PrimaryItem::parse(&file).unwrap();
            assert_eq!(item.color, Some(YUV));
            assert_eq!(item.av1_config.unwrap(), &config);
            let channels = if config[2] & 0x10 != 0 { 1 } else { 3 };
            assert_eq!(
                item.pixel_depths.unwrap(),
                &[format.bit_depth(); 3][..channels]
            );
            let decoded = decode_planar(&file).unwrap();
            assert_eq!((decoded.width, decoded.height), (w, h));
            assert_eq!(decoded.format, format);
            assert_eq!(decoded.source_color, YUV);
            assert_eq!(decoded.bytes, original);
        }
    }
}

#[cfg(feature = "bench")]
#[test]
fn tight_odd_wide_planes_realign_and_validate_before_codec_calls() {
    use heif_avif::bench;
    for (format, _) in PLANAR_CASES {
        if format.bit_depth() == 8 {
            continue;
        }
        let source = planar(17, 13, format);
        let mut storage = vec![0; source.bytes.len() + 1];
        let start = 1 - storage.as_ptr().align_offset(2);
        let bytes = &mut storage[start..start + source.bytes.len()];
        bytes.copy_from_slice(&source.bytes);
        let encode = |bytes: &[u8], timing: &mut bench::Timing| {
            bench::encode_planar(
                bytes,
                source.width,
                source.height,
                source.format,
                EncodeMode::Lossless,
                1,
                Some(timing),
            )
        };
        let mut timing = bench::Timing::default();
        let file = encode(bytes, &mut timing).unwrap();
        assert!(timing.calls > 0);
        assert_eq!(file, encode_planar(&source, EncodeMode::Lossless).unwrap());
        assert_eq!(decode_planar(&file).unwrap().bytes, source.bytes);

        *bytes.last_mut().unwrap() |= 1 << (format.bit_depth() - 8);
        let mut failed = bench::Timing::default();
        assert!(matches!(
            encode(bytes, &mut failed),
            Err(EncodeError::Invalid(_))
        ));
        assert_eq!(failed.calls, 0);
    }
}

#[test]
fn native_lossy_quality_reaches_the_codec_at_all_depths() {
    for (format, config) in PLANAR_CASES {
        let image = planar(65, 47, format);
        let low = encode_planar(&image, EncodeMode::Lossy(0)).unwrap();
        let q80 = encode_planar(&image, EncodeMode::Lossy(80)).unwrap();
        let high = encode_planar(&image, EncodeMode::Lossy(90)).unwrap();
        assert_ne!(low, high);
        for file in [low, q80, high] {
            let item = PrimaryItem::parse(&file).unwrap();
            assert_eq!(item.color, Some(YUV));
            assert_eq!(item.av1_config.unwrap(), &config);
            let decoded = decode_planar(&file).unwrap();
            assert_eq!(decoded.format, format);
            assert_eq!(decoded.bytes.len(), image.bytes.len());
            assert_eq!(decoded.source_color, YUV);
        }
    }
}

#[test]
fn reject_wrong_plane_lengths_and_nonzero_high_bits() {
    for (format, _) in PLANAR_CASES {
        let mut image = planar(5, 3, format);
        if format.bit_depth() > 8 {
            // Corrupt the last sample of each present plane independently.
            let plane_ends = match format {
                Format::I400p10 | Format::I400p12 => &[15][..],
                Format::I420p10 | Format::I420p12 => &[15, 21, 27],
                Format::I422p10 | Format::I422p12 => &[15, 24, 33],
                Format::I444p10 | Format::I444p12 => &[15, 30, 45],
                _ => unreachable!(),
            };
            let overflow = 1 << (format.bit_depth() - 8);
            for &end in plane_ends {
                image.bytes[end * 2 - 1] |= overflow;
                for mode in [EncodeMode::Lossy(80), EncodeMode::Lossless] {
                    assert_eq!(
                        encode_planar(&image, mode),
                        Err(EncodeError::Invalid("planar samples"))
                    );
                }
                image.bytes[end * 2 - 1] &= !overflow;
            }
        }
        let len = image.bytes.len();
        image.bytes.push(0);
        assert!(encode_planar(&image, EncodeMode::Lossless).is_err());
        image.bytes.truncate(len - 1);
        assert!(encode_planar(&image, EncodeMode::Lossy(80)).is_err());
    }
}

#[test]
fn lossless_rgb_round_trip_uses_identity_gbr() {
    let identity = Nclx { matrix: 0, ..YUV };
    for (w, h) in [(1, 1), (5, 3), (32, 31), (129, 97)] {
        let rgb: Vec<u8> = (0..3 * w * h).map(|i| (i * 73 + i / 5) as u8).collect();
        let file = encode_lossless(&rgb, w, h).unwrap();
        let item = PrimaryItem::parse(&file).unwrap();
        assert_eq!(item.color, Some(identity));
        assert_eq!(item.av1_config.unwrap(), &[0x81, 0x20, 0x02, 0]);
        assert_eq!(item.pixel_depths.unwrap(), &[8; 3]);
        let planes = decode_planar(&file).unwrap();
        assert_eq!(planes.format, Format::I444);
        assert_eq!(planes.source_color, identity);
        assert_eq!(planes.bytes.len(), rgb.len());
        for (plane, c) in planes.bytes.chunks_exact((w * h) as usize).zip([1, 2, 0]) {
            assert!(plane.iter().eq(rgb[c..].iter().step_by(3)));
        }
        assert_eq!(decode(&file).unwrap().rgb, rgb);
    }
}

#[test]
fn reject_unsupported_source_metadata_and_invalid_samples() {
    let mut image = planar(5, 3, Format::I420p10);
    for profile in [
        Nclx {
            full_range: false,
            ..YUV
        },
        Nclx { matrix: 0, ..YUV },
        Nclx { transfer: 1, ..YUV },
        Nclx {
            primaries: 9,
            ..YUV
        },
    ] {
        image.source_color = profile;
        assert!(encode_planar(&image, EncodeMode::Lossless).is_err());
    }
    image.source_color = YUV;
    assert!(encode_planar(&image, EncodeMode::Lossy(101)).is_err());
    image.width = u32::MAX;
    assert_eq!(
        encode_planar(&image, EncodeMode::Lossless),
        Err(EncodeError::Limit)
    );
    assert!(encode_lossless(&[0; 4], 1, 1).is_err());
    assert!(encode_lossless(&[], 0, 1).is_err());
    assert_eq!(encode_lossless(&[], 1, 65536), Err(EncodeError::Limit));
}

#[test]
fn quality_and_threads_reach_the_encoder() {
    let rgb: Vec<_> = (0..128 * 96 * 3)
        .map(|i| ((i * 77 + i / 11) % 256) as u8)
        .collect();
    let low = encode(&rgb, 128, 96, 0).unwrap();
    let high = encode_with_threads(&rgb, 128, 96, 100, 2).unwrap();
    assert_ne!(low, high);
    assert!(decode(&low).is_ok() && decode(&high).is_ok());
}

#[test]
fn thread_budgets_apply_to_lossless_rgb_and_native_planes() {
    let (w, h) = (65, 63);
    let rgb: Vec<_> = (0..3 * w * h).map(|i| (i * 73 + i / 5) as u8).collect();
    assert_eq!(
        encode_lossless_with_threads(&rgb, w, h, 1),
        encode_lossless(&rgb, w, h)
    );
    let file = encode_lossless_with_threads(&rgb, w, h, 2).unwrap();
    assert_eq!(decode(&file).unwrap().rgb, rgb);

    let image = planar(w, h, Format::I422p12);
    for mode in [EncodeMode::Lossless, EncodeMode::Lossy(80)] {
        assert_eq!(
            encode_planar_with_threads(&image, mode, 1),
            encode_planar(&image, mode)
        );
        let file = encode_planar_with_threads(&image, mode, 2).unwrap();
        let decoded = decode_planar(&file).unwrap();
        assert_eq!(decoded.format, image.format);
        if mode == EncodeMode::Lossless {
            assert_eq!(decoded.bytes, image.bytes);
        }
    }
}

#[test]
fn reject_invalid_thread_counts_and_quality_for_native_encoders() {
    let image = planar(5, 3, Format::I420p10);
    for threads in [0, 65] {
        let error = EncodeError::Invalid("thread count");
        assert_eq!(
            encode_lossless_with_threads(&[0; 45], 5, 3, threads),
            Err(error)
        );
        assert_eq!(
            encode_planar_with_threads(&image, EncodeMode::Lossless, threads),
            Err(error)
        );
    }
    // The upper thread limit is valid, so validation reaches the quality check.
    assert_eq!(
        encode_planar_with_threads(&image, EncodeMode::Lossy(101), 64),
        Err(EncodeError::Invalid("quality"))
    );
}

#[test]
fn rejects_bad_input_before_calling_the_codec() {
    assert_eq!(
        encode(&[], 0, 10, 80),
        Err(EncodeError::Invalid("dimensions"))
    );
    assert_eq!(encode(&[], u32::MAX, 2, 80), Err(EncodeError::Limit));
    assert_eq!(encode(&[], 16384, 16384, 80), Err(EncodeError::Limit));
    for rgb in [&[0; 2][..], &[0; 4]] {
        assert!(matches!(
            encode(rgb, 1, 1, 80),
            Err(EncodeError::Invalid(_))
        ));
    }
    assert!(encode(&[0; 3], 1, 1, 101).is_err());
    for threads in [0, 65] {
        assert!(encode_with_threads(&[0; 3], 1, 1, 80, threads).is_err());
    }
}

// libheif v1.23.7 tests/encode.cc, "AVIF ispe odd size": only
// the normal-orientation branch. fill_new_plane uses 128 for Y, U and V.
#[test]
fn upstream_odd_ispe_normal_orientation() {
    let mut input = planar(121, 99, Format::I420);
    input.bytes.fill(128);
    let file = encode_planar(&input, EncodeMode::Lossy(80)).unwrap();
    let item = PrimaryItem::parse(&file).unwrap();
    assert!(item.width >= 121 && item.height >= 99);
    let visible = decode_planar(&file).unwrap();
    assert_eq!((visible.width, visible.height), (121, 99));
}

#[test]
#[ignore = "requires libaom built with CONFIG_AV1_HIGHBITDEPTH=0"]
fn eight_bit_only_backend() {
    for (format, _) in PLANAR_CASES {
        let input = planar(129, 97, format);
        for mode in [EncodeMode::Lossy(80), EncodeMode::Lossless] {
            let encoded = encode_planar(&input, mode);
            if format.bit_depth() == 8 {
                assert!(!encoded.unwrap().is_empty());
            } else {
                assert_eq!(encoded.unwrap_err(), EncodeError::Codec);
            }
        }
    }
}

#[test]
fn sequence_quantizers_are_independent_and_fixed_at_the_first_frame() {
    use heif_avif::{SequenceDecoder, SequenceEncoder, SequenceEncodingOptions};
    let color = planar(64, 64, Format::I420);
    let alpha = planar(64, 64, Format::I400);
    for lossless_alpha in [true, false] {
        let mut encoder = SequenceEncoder::new(SequenceEncodingOptions {
            color: EncodeMode::Lossy(55),
            alpha: EncodeMode::Lossy(55),
            keyframe_interval: 1,
            ..Default::default()
        })
        .unwrap();
        let (c, a) = if lossless_alpha {
            ((0, 63), (0, 0))
        } else {
            ((0, 0), (0, 63))
        };
        encoder.set_aom_quantizers(c, a).unwrap();
        assert!(encoder.set_aom_quantizers((1, 0), (0, 63)).is_err());
        assert!(encoder.set_aom_quantizers((0, 63), (1, 64)).is_err());
        encoder.push_frame(&color, Some(&alpha), 41).unwrap();
        assert!(encoder.set_aom_quantizers(a, c).is_err());
        encoder.push_frame(&color, Some(&alpha), 43).unwrap();
        let bytes = encoder.finish().unwrap();
        let mut decoder = SequenceDecoder::new(&bytes).unwrap();
        for duration in [41, 43] {
            let frame = decoder.next().unwrap().unwrap();
            assert_eq!(frame.duration, duration);
            assert_eq!(frame.image.bytes == color.bytes, !lossless_alpha);
            assert_eq!(frame.alpha.unwrap().bytes == alpha.bytes, lossless_alpha);
        }
        assert!(decoder.next().is_none());
    }
}
