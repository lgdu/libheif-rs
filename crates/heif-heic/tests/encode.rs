// SPDX-License-Identifier: LGPL-3.0-or-later
#![cfg(feature = "encode")]
use heif_core::{FileType, Nclx, PrimaryItem};
use heif_heic::{EncodeError, decode, encode, encode_with_threads};
use std::borrow::Cow;

fn pixels(w: u32, h: u32) -> Vec<u8> {
    (0..3 * w * h)
        .map(|i| ((i * 23 + i / 7) % 256) as u8)
        .collect()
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
