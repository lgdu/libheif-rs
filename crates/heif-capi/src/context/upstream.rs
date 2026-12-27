// SPDX-License-Identifier: LGPL-3.0-or-later
//! Behavioral ports of libheif 1.23.7 layout and color-property tests.
use super::*;
use crate::{image::unci, metadata::properties, relations::Tiling};
use heif_core::{Boxes, ImageIndex, RegionWriter, uncompressed::Layout};

impl Context {
    pub(crate) fn test_empty() -> Box<Self> {
        // SAFETY: take unique ownership of the freshly allocated context.
        unsafe { Box::from_raw(heif_context_alloc()) }
    }

    pub(crate) fn test_open(file: Vec<u8>, max: u64) -> Box<Self> {
        let mut c = Self::test_empty();
        if max != 0 {
            // SAFETY: no concurrent users of this private test context.
            unsafe { c.limits.test_update(|l| l.max_total_memory = max) };
        }
        c.read(Input::Owned(file))
            .unwrap_or_else(|e| panic!("read {} {}", e.code, e.subcode));
        c
    }

    pub(crate) fn test_primary(&self) -> Handle {
        let doc = self.doc.as_ref().unwrap();
        doc.handle(doc.primary.id)
            .unwrap_or_else(|e| panic!("handle {} {}", e.code, e.subcode))
    }
}

fn data(name: &str) -> Vec<u8> {
    let root =
        std::path::PathBuf::from(std::env::var_os("LIBHEIF_TESTS").expect("set LIBHEIF_TESTS"));
    std::fs::read(root.join("data").join(name)).unwrap()
}

#[test]
#[ignore = "requires LIBHEIF_TESTS from 1.23.7"]
fn upstream_file_layout() {
    let c = Context::test_open(data("uncompressed_comp_ABGR.heif"), 0);
    assert!(ImageIndex::parse(c.bytes()).is_ok());
}
#[test]
#[ignore = "requires LIBHEIF_TESTS from 1.23.7"]
fn upstream_ftyp_limit_is_not_missing() {
    let mut c = Context::test_empty();
    // SAFETY: no concurrent users of this private test context.
    unsafe { c.limits.test_update(|l| l.max_number_of_file_brands = 1) };
    let e = c
        .read(Input::Owned(data("uncompressed_comp_ABGR.heif")))
        .unwrap_err();
    assert_eq!((e.code, e.subcode), (6, 1000));
}
#[test]
#[ignore = "requires LIBHEIF_TESTS from 1.23.7"]
fn upstream_ftyp_zero_means_unlimited() {
    let mut c = Context::test_empty();
    // SAFETY: no concurrent users of this private test context.
    unsafe { c.limits.test_update(|l| l.max_number_of_file_brands = 0) };
    assert!(
        c.read(Input::Owned(data("uncompressed_comp_ABGR.heif")))
            .is_ok()
    );
    assert_eq!(
        heif_core::FileType::parse(c.bytes())
            .unwrap()
            .compatible_brands()
            .count(),
        2
    );
}

fn tail_box(name: &str, kind: &[u8; 4]) -> Vec<u8> {
    let file = data(name);
    let b = Boxes::new(&file).last().unwrap().unwrap();
    assert_eq!(&b.kind, kind);
    assert_eq!(&file[b.payload_offset - 8..b.payload_offset - 4], &[0; 4]);
    assert_eq!(b.payload_offset + b.payload.len(), file.len());
    file
}
#[test]
#[ignore = "requires LIBHEIF_TESTS from 1.23.7"]
fn upstream_meta_to_eof() {
    let h = Context::test_open(tail_box("meta_size_zero.avif", b"meta"), 0).test_primary();
    assert_eq!((h.info.ispe_width, h.info.ispe_height), (33, 11));
}
#[test]
#[ignore = "requires LIBHEIF_TESTS from 1.23.7"]
fn upstream_mini_to_eof() {
    let h = Context::test_open(tail_box("mini_size_zero.avif", b"mini"), 0).test_primary();
    assert_eq!((h.info.ispe_width, h.info.ispe_height), (256, 256));
}
#[test]
#[ignore = "requires LIBHEIF_TESTS from 1.23.7"]
fn upstream_moov_to_eof() {
    let file = tail_box("moov_size_zero.heif", b"moov");
    assert!(
        !heif_core::SequenceMovie::parse_for_libheif(&file)
            .unwrap()
            .tracks()
            .is_empty()
    );
    Context::test_open(file, 0);
}

#[test]
#[ignore = "requires LIBHEIF_TESTS from 1.23.7"]
fn upstream_oversized_clap() {
    for name in ["height", "width", "irot180", "irot90"] {
        let c = Context::test_open(data(&format!("clap_oversized_ispe_{name}.avif")), 0);
        let h = c.test_primary();
        let tiling = || {
            let mut output = Tiling::default();
            // SAFETY: live handle and uniquely borrowed writable result.
            let err = unsafe {
                crate::relations::tiles::heif_image_handle_get_image_tiling(&h, 1, &mut output)
            };
            (err.code, err.subcode)
        };
        assert_eq!(tiling(), (6, 1000), "{name}");
        // SAFETY: no concurrent users of this private test context.
        unsafe { c.limits.test_update(|l| l.max_image_size_pixels = 0) };
        assert_eq!(tiling(), (2, 120), "{name}");
        let [mut a, mut b, mut d, mut e] = [-1; 4];
        // SAFETY: four output slots are distinct, caller owns both context and handle.
        unsafe {
            crate::metadata::property::heif_item_get_property_transform_crop_borders(
                Some(&c),
                h.info.id,
                0,
                64,
                -1,
                &mut a,
                &mut b,
                &mut d,
                &mut e,
            )
        };
        assert_eq!([a, b, d, e], [0; 4]);
    }
}

fn color_count(file: &[u8], id: u32) -> usize {
    properties(file, id)
        .iter()
        .filter(|b| &b.kind == b"colr")
        .count()
}

#[test]
#[ignore = "requires LIBHEIF_TESTS from 1.23.7"]
fn upstream_profile_read_once() {
    let h = Context::test_open(data("clap_cropped.avif"), 0).test_primary();
    for _ in 0..2 {
        assert!(h.profiles().nclx.is_some());
        assert!(h.profiles().icc.is_none());
        assert_eq!(color_count(h.bytes(), h.info.id), 1);
    }
}

fn rgb_image() -> crate::image::Image {
    let mut raw = Layout::rgb(8, false).blank(8, 8).unwrap();
    for plane in &mut raw.planes {
        plane.fill(128);
    }
    let mut img = unci::from_raw(raw, 1, 10).unwrap_or_else(|e| panic!("image {}", e.code));
    img.profiles.icc = Some((u32::from_be_bytes(*b"prof"), vec![1, 2, 3, 4]));
    img
}

#[test]
fn upstream_profile_setting_is_not_an_association() {
    let mut image = rgb_image();
    // Only an explicit write associates the image profile with an item.
    let raw = unci::convert(&image)
        .unwrap_or_else(|e| panic!("convert {}", e.code))
        .encode()
        .unwrap();
    let id = ImageIndex::parse(&raw).unwrap().primary_id();
    image.profiles.nclx = Some(heif_core::Nclx {
        primaries: 1,
        transfer: 13,
        matrix: 6,
        full_range: true,
    });
    assert!(image.profiles.nclx.is_some());
    assert_eq!(image.profiles.icc.unwrap().1, [1, 2, 3, 4]);
    assert_eq!(color_count(&raw, id), 0);
    let rewritten = RegionWriter::new(&raw)
        .unwrap()
        .write_with_property(id, *b"colr", b"nclx\0\x01\0\x0d\0\x06\x80", false)
        .unwrap();
    assert_eq!(color_count(&rewritten, id), 1);
    assert!(
        ImageIndex::parse(&rewritten)
            .unwrap()
            .primary()
            .unwrap()
            .color
            .is_some()
    );
}

#[test]
fn upstream_encode_explicit_profile() {
    let image = rgb_image();
    let mut c = Context::test_empty();
    // SAFETY: default options do not reference external parameter blocks.
    let h = unsafe { unci::encode(&mut c, &image, &Default::default(), None, false) }
        .unwrap_or_else(|e| panic!("encode {} {}", e.code, e.subcode));
    assert_eq!(color_count(c.bytes(), h.info.id), 1);
    assert_eq!(h.profiles().icc.unwrap().1, [1, 2, 3, 4]);
}
