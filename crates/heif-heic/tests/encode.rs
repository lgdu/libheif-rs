// SPDX-License-Identifier: LGPL-3.0-or-later
#![cfg(feature = "encode")]
use heif_core::{FileType, Nclx, PrimaryItem};
use heif_heic::{
    EncodeError, EncodeMode, Format, PlanarImage, decode, decode_planar, encode, encode_lossless,
    encode_lossless_with_threads, encode_planar, encode_planar_in_place,
    encode_planar_in_place_with_threads, encode_planar_with_threads, encode_with_threads,
    planar_input_capacity,
};
use std::borrow::Cow;

const PLANAR_FORMATS: [Format; 12] = [
    Format::I400,
    Format::I400p10,
    Format::I400p12,
    Format::I420,
    Format::I420p10,
    Format::I420p12,
    Format::I422,
    Format::I422p10,
    Format::I422p12,
    Format::I444,
    Format::I444p10,
    Format::I444p12,
];

fn pixels(w: u32, h: u32) -> Vec<u8> {
    (0..3 * w * h)
        .map(|i| ((i * 23 + i / 7) % 256) as u8)
        .collect()
}

fn planar(width: u32, height: u32, format: Format) -> PlanarImage {
    let chroma = match format {
        Format::I400 | Format::I400p10 | Format::I400p12 => 0,
        Format::I420 | Format::I420p10 | Format::I420p12 => width.div_ceil(2) * height.div_ceil(2),
        Format::I422 | Format::I422p10 | Format::I422p12 => width.div_ceil(2) * height,
        Format::I444 | Format::I444p10 | Format::I444p12 => width * height,
    };
    let samples = width * height + 2 * chroma;
    let bytes = if format.bit_depth() > 8 {
        let mask = (1u16 << format.bit_depth()) - 1;
        (0..samples)
            .flat_map(|i| ((i * 331 + 7) as u16 & mask).to_le_bytes())
            .collect()
    } else {
        (0..samples).map(|i| (i * 193 + 5) as u8).collect()
    };
    PlanarImage {
        width,
        height,
        source_color: Nclx {
            primaries: 1,
            transfer: 13,
            matrix: 6,
            full_range: true,
        },
        format,
        bytes,
    }
}

#[test]
fn hevc_ispe_odd_size_and_visible_aperture() {
    // Includes the normal orientation from libheif v1.23.7 tests/encode.cc.
    // Test tiny, one-axis padding, no padding, then both axes again in process.
    for (w, h) in [
        (121, 99),
        (1, 1),
        (31, 64),
        (32, 32),
        (49, 98),
        (63, 64),
        (64, 31),
        (64, 64),
        (95, 96),
        (128, 97),
        (130, 98),
        (129, 97),
    ] {
        let file = encode(&pixels(w, h), w, h, 80).unwrap();
        let ftyp = FileType::parse(&file).unwrap();
        assert_eq!(ftyp.major_brand, *b"heic");
        for brand in [b"heic", b"mif1"] {
            assert!(ftyp.compatible_brands().any(|b| &b == brand));
        }
        assert_eq!(
            ftyp.compatible_brands().any(|b| &b == b"miaf"),
            (w | h) & 1 == 0
        );
        let item = PrimaryItem::parse(&file).unwrap();
        let size = (w.max(64).next_multiple_of(2), h.max(64).next_multiple_of(2));
        assert_eq!((item.width, item.height), size);
        assert_eq!(item.clean_aperture.is_some(), size != (w, h));
        assert_eq!(item.kind, *b"hvc1");
        assert!(matches!(item.data, Cow::Borrowed(_)));
        assert_eq!(item.pixel_depths, Some([8, 8, 8].as_slice()));
        assert!(!item.has_auxiliary && !item.has_orientation);
        let hvcc = item.hevc_config.unwrap();
        assert_eq!(hvcc[0], 1);
        assert_eq!(hvcc[21] & 3, 3);
        assert_eq!(hvcc[22], 3);
        let mut data = &hvcc[23..];
        for kind in [32, 33, 34] {
            assert_eq!(data[0] & 63, kind);
            assert_eq!(data[1..3], [0, 1]);
            assert_eq!(data[5] >> 1, kind);
            data = &data[5 + usize::from(u16::from_be_bytes([data[3], data[4]]))..];
        }
        assert!(data.is_empty());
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

#[test]
fn mixed_sizes_are_stable_across_concurrent_encoders() {
    // Each worker alternates 16, 32 and 64 pixel CTUs. The first three
    // images share 64x64 storage, so padding cannot select the CTU.
    let cases = [
        (1, 1),
        (32, 32),
        (64, 64),
        (64, 31),
        (49, 98),
        (65, 65),
        (17, 80),
        (63, 64),
        (96, 64),
    ]
    .map(|(w, h)| {
        let rgb = pixels(w, h);
        let file = encode(&rgb, w, h, 80).unwrap();
        (w, h, rgb, file)
    });
    let start = std::sync::Barrier::new(3);
    std::thread::scope(|scope| {
        for worker in 0..3 {
            let (cases, start) = (&cases, &start);
            scope.spawn(move || {
                start.wait();
                for i in 0..cases.len() {
                    let (w, h, rgb, expected) = &cases[(worker + i) % cases.len()];
                    let file = encode(rgb, *w, *h, 80).unwrap();
                    assert!(file == *expected, "output changed at {w}x{h}");
                }
            });
        }
    });
}

#[test]
fn quality_and_thread_budget() {
    let rgb = pixels(128, 96);
    let low = encode(&rgb, 128, 96, 0).unwrap();
    let high = encode(&rgb, 128, 96, 100).unwrap();
    assert_ne!(low, high);
    assert!(decode(&low).is_ok() && decode(&high).is_ok());
    let threaded = encode_with_threads(&rgb, 128, 96, 80, 2).unwrap();
    assert!(decode(&threaded).is_ok());
}

#[test]
fn thread_budgets_apply_to_lossless_rgb_and_both_planar_inputs() {
    let (w, h) = (65, 63);
    let rgb = pixels(w, h);
    assert_eq!(
        encode_lossless_with_threads(&rgb, w, h, 1),
        encode_lossless(&rgb, w, h)
    );
    let file = encode_lossless_with_threads(&rgb, w, h, 2).unwrap();
    assert_eq!(decode(&file).unwrap().rgb, rgb);

    let image = planar(w, h, Format::I422p12);
    let mut reusable = planar(w, h, image.format);
    let capacity = planar_input_capacity(w, h, image.format).unwrap();
    reusable
        .bytes
        .reserve_exact(capacity - reusable.bytes.len());
    let allocation = (reusable.bytes.as_ptr(), reusable.bytes.capacity());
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
        reusable.bytes.clone_from(&image.bytes);
        assert_eq!(
            encode_planar_in_place_with_threads(&mut reusable, mode, 2).unwrap(),
            file
        );
        assert!(reusable.bytes.is_empty());
        assert_eq!(
            (reusable.bytes.as_ptr(), reusable.bytes.capacity()),
            allocation
        );
    }
}

#[test]
fn invalid_thread_counts_and_quality_leave_the_input_intact() {
    let mut image = planar(5, 3, Format::I420p10);
    let capacity = planar_input_capacity(5, 3, image.format).unwrap();
    image.bytes.reserve_exact(capacity - image.bytes.len());
    let original = image.bytes.clone();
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
        assert_eq!(
            encode_planar_in_place_with_threads(&mut image, EncodeMode::Lossless, threads),
            Err(error)
        );
        assert_eq!(image.bytes, original);
    }
    // The upper thread limit is valid, so validation reaches the quality check.
    let mode = EncodeMode::Lossy(101);
    let error = EncodeError::Invalid("quality");
    assert_eq!(encode_planar_with_threads(&image, mode, 64), Err(error));
    assert_eq!(
        encode_planar_in_place_with_threads(&mut image, mode, 64),
        Err(error)
    );
    assert_eq!(image.bytes, original);
}

#[test]
fn reject_invalid_inputs_before_codec() {
    use EncodeError::{Invalid, Limit};
    assert_eq!(encode(&[], 0, 1, 80), Err(Invalid("dimensions")));
    for (w, h) in [
        (u32::MAX, 2),
        (65535, 65535),
        (65536, 64),
        (16384, 8705),
        (16385, 8703), // only the padded dimensions exceed MAX_PIXELS
    ] {
        assert_eq!(encode(&[], w, h, 80), Err(Limit));
    }
    for len in [0, 2, 4] {
        assert_eq!(
            encode(&[0; 4][..len], 1, 1, 80),
            Err(Invalid("RGB8 buffer length"))
        );
    }
    assert_eq!(encode(&[0; 3], 1, 1, 101), Err(Invalid("quality")));
    for threads in [0, 65] {
        assert_eq!(
            encode_with_threads(&[0; 3], 1, 1, 80, threads),
            Err(Invalid("thread count"))
        );
    }
}

#[test]
fn planar_lossless_preserves_all_samples_and_metadata() {
    // Cover x265's minimum size, independent horizontal and vertical
    // padding and the even-width, odd-height 4:2:2 MIAF case.
    for (w, h) in [
        (1, 1),
        (5, 3),
        (62, 65),
        (63, 64),
        (64, 63),
        (64, 64),
        (66, 98),
        (128, 97),
        (129, 97),
    ] {
        for format in PLANAR_FORMATS {
            let input = planar(w, h, format);
            let file = encode_planar(&input, EncodeMode::Lossless).unwrap();
            let brand = if format == Format::I420 {
                b"heic"
            } else {
                b"heix"
            };
            let file_type = FileType::parse(&file).unwrap();
            assert_eq!(file_type.major_brand, *brand);
            let (chroma_id, aligned) = match format {
                Format::I400 | Format::I400p10 | Format::I400p12 => (0, true),
                Format::I420 | Format::I420p10 | Format::I420p12 => (1, (w | h) & 1 == 0),
                Format::I422 | Format::I422p10 | Format::I422p12 => (2, w & 1 == 0),
                Format::I444 | Format::I444p10 | Format::I444p12 => (3, true),
            };
            // The MIAF HEVC profiles supported by libheif stop at 10 bits.
            assert_eq!(
                file_type.compatible_brands().any(|b| b == *b"miaf"),
                aligned && format.bit_depth() <= 10
            );
            let item = PrimaryItem::parse(&file).unwrap();
            assert_eq!(item.color, Some(input.source_color));
            let padded = (w.max(64).next_multiple_of(2), h.max(64).next_multiple_of(2));
            assert_eq!((item.width, item.height), padded);
            assert_eq!(item.clean_aperture.is_some(), padded != (w, h));
            let planes = if chroma_id == 0 { 1 } else { 3 };
            assert_eq!(
                item.pixel_depths.unwrap(),
                &[format.bit_depth(); 3][..planes]
            );
            let config = item.hevc_config.unwrap();
            assert_eq!(config[16] & 3, chroma_id);
            assert_eq!(config[17] & 7, format.bit_depth() - 8);
            assert_eq!(config[18] & 7, format.bit_depth() - 8);
            let output = decode_planar(&file).unwrap();
            assert_eq!((output.width, output.height), (w, h));
            assert_eq!(output.source_color, input.source_color);
            assert_eq!(output.format, format);
            assert!(output.bytes == input.bytes, "{format:?} at {w}x{h}");
        }
    }
}

#[cfg(feature = "bench")]
#[test]
fn misaligned_ten_bit_input_matches_aligned_odd_size() {
    let image = planar(63, 65, Format::I420p10);
    let expected = encode_planar(&image, EncodeMode::Lossless).unwrap();
    let mut raw = vec![0; image.bytes.len() + 1];
    let offset = 1 - raw.as_ptr().align_offset(2);
    let input = &mut raw[offset..offset + image.bytes.len()];
    input.copy_from_slice(&image.bytes);
    let actual = heif_heic::bench::encode_planar(
        input,
        image.width,
        image.height,
        image.format,
        EncodeMode::Lossless,
        1,
        None,
    )
    .unwrap();
    assert_eq!(actual, expected);
}

#[test]
fn planar_lossy_quality_preserves_source_format() {
    for format in PLANAR_FORMATS {
        let input = planar(97, 65, format);
        let low = encode_planar(&input, EncodeMode::Lossy(0)).unwrap();
        let high = encode_planar(&input, EncodeMode::Lossy(100)).unwrap();
        assert_ne!(low, high);
        for file in [low, high] {
            let output = decode_planar(&file).unwrap();
            assert_eq!(output.format, format);
            assert_eq!(output.source_color, input.source_color);
            assert_eq!((output.width, output.height), (97, 65));
            assert_eq!(output.bytes.len(), input.bytes.len());
        }
    }
}

#[test]
fn in_place_reuses_one_allocation_and_matches_read_only_encoding() {
    // Tiny, unchanged, width-only, height-only and both-axis expansion.
    for (w, h) in [(1, 1), (5, 3), (64, 64), (65, 66), (66, 65), (129, 97)] {
        for format in PLANAR_FORMATS {
            let reference = planar(w, h, format);
            let capacity = planar_input_capacity(w, h, format).unwrap();
            let padded = planar(
                w.max(64).next_multiple_of(2),
                h.max(64).next_multiple_of(2),
                format,
            );
            assert_eq!(capacity, padded.bytes.len());
            let mut input = PlanarImage {
                width: w,
                height: h,
                source_color: reference.source_color,
                format,
                bytes: Vec::with_capacity(capacity),
            };
            let allocation = (input.bytes.as_ptr(), input.bytes.capacity());
            for mode in [EncodeMode::Lossless, EncodeMode::Lossy(80)] {
                input.bytes.extend_from_slice(&reference.bytes);
                let expected = encode_planar(&reference, mode).unwrap();
                let actual = encode_planar_in_place(&mut input, mode).unwrap();
                assert!(actual == expected, "{format:?} at {w}x{h} in {mode:?}");
                assert!(input.bytes.is_empty());
                assert_eq!((input.bytes.as_ptr(), input.bytes.capacity()), allocation);
                assert_eq!((input.width, input.height, input.format), (w, h, format));
                assert_eq!(input.source_color, reference.source_color);
            }
        }
    }
}

#[test]
fn in_place_validation_preserves_the_visible_planes() {
    use EncodeError::{Invalid, Limit};
    use EncodeMode::{Lossless, Lossy};
    let format = Format::I422p10;
    assert_eq!(
        planar_input_capacity(0, 1, format),
        Err(Invalid("dimensions"))
    );
    for (w, h) in [(u32::MAX, 1), (65536, 64), (16385, 8703)] {
        assert_eq!(planar_input_capacity(w, h, format), Err(Limit));
    }
    let check = |input: &mut PlanarImage, mode, error| {
        let original = input.bytes.clone();
        let allocation = (input.bytes.as_ptr(), input.bytes.capacity());
        assert_eq!(encode_planar_in_place(input, mode), Err(error));
        assert_eq!(input.bytes, original);
        assert_eq!((input.bytes.as_ptr(), input.bytes.capacity()), allocation);
    };
    let mut input = planar(7, 5, format);
    let capacity = planar_input_capacity(7, 5, format).unwrap();
    let mut short = Vec::with_capacity(capacity - 1);
    short.extend_from_slice(&input.bytes);
    input.bytes = short;
    check(&mut input, Lossless, Invalid("planar input capacity"));
    input.bytes.reserve_exact(capacity - input.bytes.len());
    check(&mut input, Lossy(101), Invalid("quality"));
    input.source_color.matrix = 0;
    check(&mut input, Lossless, Invalid("color profile"));
    input.source_color.matrix = 6;
    input.width = 0;
    check(&mut input, Lossless, Invalid("dimensions"));
    input.width = 7;
    *input.bytes.last_mut().unwrap() = 4;
    check(&mut input, Lossless, Invalid("planar samples"));
    input.bytes.pop();
    check(&mut input, Lossless, Invalid("planar samples"));
}

#[test]
fn reject_out_of_range_twelve_bit_samples_before_consuming_input() {
    let error = EncodeError::Invalid("planar samples");
    for format in [
        Format::I400p12,
        Format::I420p12,
        Format::I422p12,
        Format::I444p12,
    ] {
        let mut input = planar(5, 3, format);
        let capacity = planar_input_capacity(5, 3, format).unwrap();
        input.bytes.reserve_exact(capacity - input.bytes.len());
        let last = input.bytes.len() - 2;
        input.bytes[last..].copy_from_slice(&4095u16.to_le_bytes());
        let file = encode_planar(&input, EncodeMode::Lossless).unwrap();
        assert_eq!(decode_planar(&file).unwrap().bytes, input.bytes);
        input.bytes[last..].copy_from_slice(&4096u16.to_le_bytes());
        let original = input.bytes.clone();
        let allocation = (input.bytes.as_ptr(), input.bytes.capacity());
        for mode in [EncodeMode::Lossy(80), EncodeMode::Lossless] {
            assert_eq!(encode_planar(&input, mode), Err(error));
            assert_eq!(encode_planar_in_place(&mut input, mode), Err(error));
            assert_eq!(input.bytes, original);
            assert_eq!((input.bytes.as_ptr(), input.bytes.capacity()), allocation);
        }
    }
}

#[cfg(feature = "bench")]
#[test]
fn in_place_checks_threads_before_moving_samples() {
    let mut image = planar(65, 63, Format::I420);
    let capacity = planar_input_capacity(65, 63, image.format).unwrap();
    image.bytes.reserve_exact(capacity - image.bytes.len());
    let original = image.bytes.clone();
    for threads in [0, 65] {
        let result = heif_heic::bench::encode_planar_in_place(
            &mut image.bytes,
            65,
            63,
            image.format,
            EncodeMode::Lossless,
            threads,
            None,
        );
        assert_eq!(result, Err(EncodeError::Invalid("thread count")));
        assert_eq!(image.bytes, original);
    }
}

#[test]
fn lossless_rgb_uses_identity_gbr_without_subsampling() {
    for (w, h) in [(1, 1), (5, 3), (64, 64), (66, 98), (129, 97)] {
        let rgb = pixels(w, h);
        let file = encode_lossless(&rgb, w, h).unwrap();
        let file_type = FileType::parse(&file).unwrap();
        assert_eq!(file_type.major_brand, *b"heix");
        assert!(file_type.compatible_brands().any(|b| b == *b"miaf"));
        let item = PrimaryItem::parse(&file).unwrap();
        assert_eq!(item.hevc_config.unwrap()[16] & 3, 3);
        assert_eq!(item.pixel_depths.unwrap(), [8; 3]);
        let planes = decode_planar(&file).unwrap();
        assert_eq!(planes.format, Format::I444);
        assert_eq!(item.color, Some(planes.source_color));
        assert_eq!(planes.source_color.matrix, 0);
        assert!(planes.source_color.full_range);
        let count = (w * h) as usize;
        for (plane, channel) in planes.bytes.chunks_exact(count).zip([1, 2, 0]) {
            assert!(
                plane
                    .iter()
                    .copied()
                    .eq(rgb[channel..].iter().copied().step_by(3))
            );
        }
        let output = decode(&file).unwrap();
        assert_eq!((output.width, output.height), (w, h));
        assert!(output.rgb == rgb, "RGB mismatch at {w}x{h}");
    }
}

#[test]
fn reject_mismatched_planar_layouts_profiles_and_samples() {
    use EncodeError::Invalid;
    use EncodeMode::{Lossless, Lossy};
    let mut input = planar(3, 3, Format::I420p10);
    assert_eq!(encode_planar(&input, Lossy(101)), Err(Invalid("quality")));
    input.source_color.full_range = false;
    assert_eq!(
        encode_planar(&input, Lossless),
        Err(Invalid("color profile"))
    );
    input.source_color.full_range = true;
    input.source_color.matrix = 0;
    assert_eq!(
        encode_planar(&input, Lossless),
        Err(Invalid("color profile"))
    );
    input.source_color.matrix = 6;
    // The original 3x3 I420p10 bytes do not fit any of these layouts.
    for format in [
        Format::I400,
        Format::I400p10,
        Format::I422,
        Format::I422p10,
        Format::I444,
        Format::I444p10,
    ] {
        input.format = format;
        assert_eq!(
            encode_planar(&input, Lossless),
            Err(Invalid("planar samples"))
        );
    }
    input.format = Format::I420p10;
    *input.bytes.last_mut().unwrap() = 4;
    assert_eq!(
        encode_planar(&input, Lossless),
        Err(Invalid("planar samples"))
    );
    input.bytes.pop();
    assert_eq!(
        encode_planar(&input, Lossless),
        Err(Invalid("planar samples"))
    );
    assert_eq!(
        encode_lossless(&[], 1, 1),
        Err(Invalid("RGB8 buffer length"))
    );
}

// libheif v1.23.7 tests/encode.cc, "HEVC ispe odd size": only
// the normal-orientation branch. fill_new_plane uses 128 for Y, U and V.
#[test]
fn upstream_odd_ispe_normal_orientation() {
    let mut input = planar(121, 99, Format::I420);
    input.bytes.fill(128);
    let file = encode_planar(&input, EncodeMode::Lossy(80)).unwrap();
    let item = PrimaryItem::parse(&file).unwrap();
    assert!(item.width >= 122 && item.height >= 100);
    let visible = decode_planar(&file).unwrap();
    assert_eq!((visible.width, visible.height), (121, 99));
}

#[test]
#[ignore = "requires a single-depth 8-bit x265 with no Main10 or Main12 libraries"]
fn eight_bit_only_backend() {
    use heif_heic::{HdrImage, HdrPrimaries, HdrTransfer, encode_hdr_with_threads};

    // An 8-bit fallback would silently invalidate the advertised HDR profile.
    let hdr = HdrImage {
        width: 9,
        height: 7,
        headroom: 2.0,
        rgb16_le: vec![0x80; 9 * 7 * 6],
    };
    for transfer in [HdrTransfer::Pq, HdrTransfer::Hlg] {
        for mode in [EncodeMode::Lossy(90), EncodeMode::Lossless] {
            let result = encode_hdr_with_threads(&hdr, HdrPrimaries::Bt2020, transfer, mode, 1);
            assert_eq!(result.unwrap_err(), EncodeError::UnsupportedBitDepth(10));
        }
    }
    for format in PLANAR_FORMATS {
        let reference = planar(129, 97, format);
        for mode in [EncodeMode::Lossy(80), EncodeMode::Lossless] {
            let mut input = planar(129, 97, format);
            let cap = planar_input_capacity(129, 97, format).unwrap();
            input.bytes.reserve_exact(cap - input.bytes.len());
            let allocation = (input.bytes.as_ptr(), input.bytes.capacity());
            let readonly = encode_planar(&reference, mode);
            let consumed = encode_planar_in_place(&mut input, mode);
            if format.bit_depth() == 8 {
                let file = readonly.unwrap();
                assert!(!file.is_empty() && file == consumed.unwrap());
                assert!(input.bytes.is_empty());
            } else {
                let error = EncodeError::UnsupportedBitDepth(format.bit_depth());
                assert_eq!(readonly.unwrap_err(), error);
                assert_eq!(consumed.unwrap_err(), error);
                assert!(input.bytes == reference.bytes);
            }
            assert_eq!((input.bytes.as_ptr(), input.bytes.capacity()), allocation);
        }
    }
}
