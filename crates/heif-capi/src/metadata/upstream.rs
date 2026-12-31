// SPDX-License-Identifier: LGPL-3.0-or-later
//! Behavioral ports of libheif 1.23.7 tests/decompression_bomb.cc.
use super::*;
const MIB: usize = 1 << 20;
fn compressed(bytes: usize, associated: bool) -> Vec<u8> {
    let raw = heif_core::uncompressed::Layout::mono(8)
        .blank(8, 8)
        .unwrap()
        .encode()
        .unwrap();
    let mut w = heif_core::RegionWriter::new(&raw).unwrap();
    let payload = heif_core::TextCompression::Brotli
        .pack(&vec![0; bytes])
        .unwrap();
    assert!(!payload.is_empty() && payload.len() < bytes);
    assert_eq!(
        w.add_metadata_block(
            associated.into(),
            *b"mime",
            b"application/octet-stream",
            b"br",
            payload
        )
        .unwrap(),
        2
    );
    w.write().unwrap()
}
#[test]
fn upstream_unreferenced_metadata_is_lazy() {
    Context::test_open(compressed(16 * MIB, false), 8 * MIB as u64);
}
#[test]
fn upstream_metadata_work_is_cumulative() {
    let c = Context::test_open(compressed(MIB, false), (MIB + MIB / 2) as u64);
    let (mut bytes, mut size, mut method) = (ptr::null_mut(), 0, 0);
    // SAFETY: outputs are valid and every returned allocation is released exactly once.
    unsafe {
        assert_eq!(
            items::heif_item_get_item_data(Some(&c), 2, &mut method, &mut bytes, &mut size).code,
            0
        );
        assert_eq!(method, 5);
        assert!(size < MIB);
        items::heif_release_item_data(&*c, &mut bytes);
        assert_eq!(
            items::heif_item_get_item_data(Some(&c), 2, ptr::null_mut(), &mut bytes, &mut size)
                .code,
            0
        );
        assert_eq!(size, MIB);
        items::heif_release_item_data(&*c, &mut bytes);
        let e = items::heif_item_get_item_data(Some(&c), 2, ptr::null_mut(), &mut bytes, &mut size);
        assert_eq!(e.subcode, 1000);
        assert!(bytes.is_null());
    }
}
#[test]
fn upstream_metadata_expansion_limited_on_read() {
    let file = compressed(40 * MIB, true);
    let h = Context::test_open(file.clone(), 8 * MIB as u64).test_primary();
    assert_eq!(blocks::heif_image_handle_get_metadata_size(Some(&h), 2), 0);
    // SAFETY: a failed expansion must return before touching the null output.
    let e = unsafe { blocks::heif_image_handle_get_metadata(Some(&h), 2, ptr::null_mut()) };
    assert_eq!(e.subcode, 1000);
    let h = Context::test_open(file, 0).test_primary();
    assert_eq!(
        blocks::heif_image_handle_get_metadata_size(Some(&h), 2),
        40 * MIB
    );
}

#[test]
fn only_wrapped_1237_xmp_can_retry_the_raw_deflate_label() {
    let payload = b"caption";
    let mut bytes = [
        120, 156, 75, 78, 44, 40, 201, 204, 207, 3, 0, 11, 137, 2, 239,
    ];
    let coding = Coding::new(Names {
        mime: b"application/rdf+xml",
        encoding: b"deflate",
        ..Default::default()
    });
    assert_eq!(coding.decode(&bytes, 7).ok().unwrap(), payload);
    assert_eq!(coding.decode(&bytes, 6).unwrap_err().subcode, 1000);
    let generic = Coding {
        xmp: false,
        ..coding
    };
    assert_eq!(generic.decode(&bytes, 7).unwrap_err().subcode, 150);
    bytes[14] ^= 1;
    assert_eq!(coding.decode(&bytes, 7).unwrap_err().subcode, 150);
}
