// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_avif::{DecodeError, decode, decode_with_threads};
use heif_core::{Nclx, PrimaryItem};
use std::borrow::Cow;

// Generated solely from run.py's 5x3 synthetic-v1 gradient, libheif
// v1.23.7, libaom 3.12.1 at quality 80. Expected pixels from the
// uninstrumented RGB8 reference worker with dav1d 1.5.1.
fn hex(s: &str) -> Vec<u8> {
    s.as_bytes()
        .chunks_exact(2)
        .map(|b| u8::from_str_radix(std::str::from_utf8(b).unwrap(), 16).unwrap())
        .collect()
}

fn image() -> Vec<u8> {
    hex(concat!(
        "0000001c6674797061766966000000006d696631617669666d696166000000d6",
        "6d657461000000000000002168646c7200000000000000007069637400000000",
        "00000000000000000000000022696c6f63000000004440000100010000000000",
        "fa000100000000000000300000002369696e6600000000000100000015696e66",
        "65020000000001000061763031000000000e7069746d00000000000100000056",
        "69707270000000386970636f0000000c6176314381000c000000001469737065",
        "0000000000000005000000030000001070697869000000000308080800000016",
        "69706d610000000000000001000103810203000000386d64617412000a081808",
        "64c1010d0684322213400208208400ed9e997316f393b85bc33fb41b21298ca0",
        "cbec5a3a427f29c59540"
    ))
}

#[test]
fn decode_odd_size_and_release_input() {
    let input = image();
    let p = PrimaryItem::parse(&input).unwrap();
    assert!(matches!(p.data, Cow::Borrowed(_)));
    let first = decode(&input).unwrap();
    let threaded = decode_with_threads(&input, 2).unwrap();
    drop(input);
    assert_eq!((first.width, first.height), (5, 3));
    assert_eq!(
        first.source_color,
        Nclx {
            primaries: 1,
            transfer: 13,
            matrix: 6,
            full_range: true
        }
    );
    assert_eq!(first.rgb, threaded.rgb);
    assert_eq!(
        first.rgb,
        hex(
            "0010000623076e0f00812204db1a003e5b3f516e52b95a3ccc6d4fff654613f51526ff288ff516a1ff28fcfe1f"
        )
    );
}

fn field(data: &[u8], tag: &[u8; 4]) -> usize {
    data.windows(4).position(|s| s == tag).unwrap() + 4
}

#[test]
fn reject_invalid_dimensions_and_unsupported_depth() {
    let mut data = image();
    let ispe = field(&data, b"ispe");
    data[ispe + 7] = 6;
    assert_eq!(
        decode(&data).unwrap_err(),
        DecodeError::Invalid("coded dimensions")
    );
    data[ispe + 4] = 0x40;
    assert_eq!(decode(&data).unwrap_err(), DecodeError::Limit);
    let mut data = image();
    let config = field(&data, b"av1C");
    data[config + 2] |= 0x40;
    assert!(matches!(decode(&data), Err(DecodeError::Unsupported(_))));
}

#[test]
fn reject_incomplete_input_and_recover_from_codec_errors() {
    let mut data = image();
    assert!(decode(&data[..data.len() - 1]).is_err());
    let start = field(&data, b"mdat");
    data[start..].fill(0);
    assert!(matches!(decode(&data), Err(DecodeError::Codec)));
    assert!(decode(&image()).is_ok());
}
