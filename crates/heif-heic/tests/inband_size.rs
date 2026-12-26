// SPDX-License-Identifier: LGPL-3.0-or-later
//! Replay libheif 1.23.7 tests/inband_coded_size_limit.cc with each enabled decoder.
use heif_core::PrimaryItem;
use heif_heic::{DecodeError, available_decoders, decode_planar_with_backend};
use std::{env, fs, path::PathBuf};

fn fixture(n: usize) -> Vec<u8> {
    let dir = PathBuf::from(env::var_os("P1110_FIXTURES").unwrap());
    fs::read(dir.join(format!("inband_coded_size_limit/{n:03}.heif"))).unwrap()
}

#[test]
#[ignore = "requires the original libheif reader inputs"]
fn upstream_p1110_heic_inband_size() {
    let bytes = fixture(2);
    let item = PrimaryItem::parse(&bytes).unwrap();
    assert_eq!(&item.kind, b"hvc1");
    assert!(available_decoders().next().is_some());
    for info in available_decoders() {
        let result = decode_planar_with_backend(&bytes, 1, info.backend);
        assert_eq!(result.err(), Some(DecodeError::Limit), "{info:?}");
    }
}
