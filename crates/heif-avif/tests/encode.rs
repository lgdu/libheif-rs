// SPDX-License-Identifier: LGPL-3.0-or-later
#![cfg(feature = "encode")]
use heif_avif::{EncodeError, decode, encode, encode_with_threads};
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
