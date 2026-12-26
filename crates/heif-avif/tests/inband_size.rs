// SPDX-License-Identifier: LGPL-3.0-or-later
//! Replay libheif 1.23.7 tests/inband_coded_size_limit.cc with each enabled decoder.
use heif_avif::{DecodeError, available_decoders, decode_planar_with_backend};
use heif_core::PrimaryItem;
use std::{env, fs, path::PathBuf};

fn fixture(n: usize) -> Vec<u8> {
    let dir = PathBuf::from(env::var_os("P1110_FIXTURES").unwrap());
    fs::read(dir.join(format!("inband_coded_size_limit/{n:03}.heif"))).unwrap()
}

#[test]
#[ignore = "requires the original libheif reader inputs"]
fn upstream_p1110_avif_inband_size() {
    let bytes = fixture(0);
    let item = PrimaryItem::parse(&bytes).unwrap();
    assert_eq!(&item.kind, b"av01");
    assert!(available_decoders().next().is_some());
    for info in available_decoders() {
        let result = decode_planar_with_backend(&bytes, 1, info.backend);
        assert_eq!(result.err(), Some(DecodeError::Limit), "{info:?}");
    }
}

#[test]
#[ignore = "requires the original libheif reader inputs"]
fn upstream_p1110_terminal_obu() {
    let bytes = fixture(1);
    let item = PrimaryItem::parse(&bytes).unwrap();
    assert_eq!((item.width, item.height), (64, 64));
    let primary = heif_avif::decode_planar(&bytes).unwrap();
    assert_eq!((primary.width, primary.height), (64, 64));
    for info in available_decoders() {
        let image = decode_planar_with_backend(&bytes, 1, info.backend).unwrap();
        assert_eq!((image.width, image.height), (64, 64));
        assert_eq!(primary.bytes, image.bytes, "{:?}", info.backend);
    }
}
