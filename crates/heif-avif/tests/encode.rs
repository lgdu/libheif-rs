// SPDX-License-Identifier: LGPL-3.0-or-later
#![cfg(feature = "encode")]
use heif_avif::{
    EncodeError, EncodeMode, Format, PlanarImage, decode, decode_planar, encode, encode_lossless,
    encode_planar, encode_with_threads,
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

fn planar(width: u32, height: u32, format: Format) -> PlanarImage {
    let samples = width * height + 2 * width.div_ceil(2) * height.div_ceil(2);
    let mut bytes = Vec::new();
    for i in 0..samples {
        // Include full-scale values and nonzero low bits in each plane.
        let value = (1023 - (i * 73 + i / 5) % 1024) as u16;
        if format == Format::I420p10 {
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
fn native_420_lossless_preserves_every_sample() {
    for (w, h) in [(1, 1), (5, 3), (31, 32), (32, 31), (64, 64), (129, 97)] {
        for (format, config, depth) in [(Format::I420, 0x0c, 8), (Format::I420p10, 0x4c, 10)] {
            let image = planar(w, h, format);
            let original = image.bytes.clone();
            let file = encode_planar(&image, EncodeMode::Lossless).unwrap();
            assert_eq!(image.bytes, original);
            let item = PrimaryItem::parse(&file).unwrap();
            assert_eq!(item.color, Some(YUV));
            assert_eq!(item.av1_config.unwrap(), &[0x81, 0, config, 0]);
            assert_eq!(item.pixel_depths.unwrap(), &[depth; 3]);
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
fn tight_odd_10bit_planes_realign_and_validate_before_codec_calls() {
    use heif_avif::bench;
    let source = planar(17, 13, Format::I420p10);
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

    *bytes.last_mut().unwrap() |= 0x04;
    let mut failed = bench::Timing::default();
    assert!(matches!(
        encode(bytes, &mut failed),
        Err(EncodeError::Invalid(_))
    ));
    assert_eq!(failed.calls, 0);
}

#[test]
fn native_lossy_quality_reaches_the_codec_at_both_depths() {
    for format in [Format::I420, Format::I420p10] {
        let image = planar(65, 47, format);
        let low = encode_planar(&image, EncodeMode::Lossy(0)).unwrap();
        let high = encode_planar(&image, EncodeMode::Lossy(90)).unwrap();
        assert_ne!(low, high);
        for file in [low, high] {
            assert_eq!(PrimaryItem::parse(&file).unwrap().color, Some(YUV));
            let decoded = decode_planar(&file).unwrap();
            assert_eq!(decoded.format, format);
            assert_eq!(decoded.bytes.len(), image.bytes.len());
            assert_eq!(decoded.source_color, YUV);
        }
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
    for format in [Format::I400, Format::I422p10, Format::I444] {
        image.format = format;
        assert!(encode_planar(&image, EncodeMode::Lossless).is_err());
    }
    image.format = Format::I420p10;
    assert!(encode_planar(&image, EncodeMode::Lossy(101)).is_err());
    // Last sample in Y, U and V. The six high padding bits must be zero.
    for index in [29, 41, 53] {
        image.bytes[index] |= 4;
        assert!(encode_planar(&image, EncodeMode::Lossless).is_err());
        image.bytes[index] &= 3;
    }
    image.bytes.pop();
    assert!(encode_planar(&image, EncodeMode::Lossless).is_err());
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
