// SPDX-License-Identifier: MIT
// Adapted from libheif 1.23.7 tests/mini_box.cc.
/*
  libheif AVC (H.264) unit tests

  MIT License

  Copyright (c) 2023 Brad Hards <bradh@frogmouth.net>

  Permission is hereby granted, free of charge, to any person obtaining a copy
  of this software and associated documentation files (the "Software"), to deal
  in the Software without restriction, including without limitation the rights
  to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
  copies of the Software, and to permit persons to whom the Software is
  furnished to do so, subject to the following conditions:

  The above copyright notice and this permission notice shall be included in all
  copies or substantial portions of the Software.

  THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
  IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
  FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
  AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
  LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
  OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
  SOFTWARE.
*/
use super::*;
const AV1: &[u8] = &[0x81, 0x20, 0, 0];
const SAMPLE: &[u8] = &[
    0x00, 0x00, 0x00, 0x10, 0x66, 0x74, 0x79, 0x70, 0x6d, 0x69, 0x66, 0x33, 0x61, 0x76, 0x69, 0x66,
    0x00, 0x00, 0x00, 0x4a, 0x6d, 0x69, 0x6e, 0x69, 0x08, 0x18, 0x80, 0xff, 0x01, 0xfe, 0x20, 0x03,
    0x40, 0x81, 0x20, 0x00, 0x00, 0x12, 0x00, 0x0a, 0x09, 0x38, 0x1d, 0xff, 0xff, 0xd8, 0x40, 0x43,
    0x41, 0xa4, 0x32, 0x26, 0x11, 0x90, 0x01, 0x86, 0x18, 0x61, 0x00, 0xb4, 0x83, 0x5a, 0x70, 0x50,
    0x8b, 0xe5, 0x7d, 0xf5, 0xc7, 0xd3, 0x6e, 0x92, 0xea, 0x80, 0x01, 0x50, 0x91, 0xc4, 0x06, 0xa3,
    0xe1, 0xca, 0x44, 0x43, 0xe7, 0xb8, 0x67, 0x43, 0xea, 0x80,
];
const DUMP0: &str = "Box: ftyp ----- (File Type)
size: 16   (header size: 8)
major brand: mif3
minor version: avif
compatible brands:\x20\n";
const DUMP1: &str = r#"Box: mini -----
size: 74   (header size: 8)
version: 0
explicit_codec_types_flag: 0
float_flag: 0
full_range_flag: 1
alpha_flag: 0
explicit_cicp_flag: 0
hdr_flag: 0
icc_flag: 0
exif_flag: 0
xmp_flag: 0
chroma_subsampling: 3
orientation: 1
width: 256
height: 256
bit_depth: 8
colour_primaries: 1
transfer_characteristics: 13
matrix_coefficients: 6
main_item_code_config size: 4
main_item_data offset: 37, size: 53
"#;
const DUMP2: &str = r#"Box: mini -----
size: 1923   (header size: 8)
version: 0
explicit_codec_types_flag: 0
float_flag: 0
full_range_flag: 1
alpha_flag: 1
explicit_cicp_flag: 0
hdr_flag: 0
icc_flag: 1
exif_flag: 0
xmp_flag: 0
chroma_subsampling: 3
orientation: 1
width: 256
height: 256
bit_depth: 8
alpha_is_premultiplied: 0
colour_primaries: 2
transfer_characteristics: 2
matrix_coefficients: 6
alpha_item_code_config size: 4
main_item_code_config size: 4
icc_data size: 672
alpha_item_data offset: 717, size: 219
main_item_data offset: 936, size: 1003
"#;
const DUMP3: &str = r#"Box: mini -----
size: 6294   (header size: 8)
version: 0
explicit_codec_types_flag: 0
float_flag: 0
full_range_flag: 1
alpha_flag: 0
explicit_cicp_flag: 0
hdr_flag: 0
icc_flag: 1
exif_flag: 1
xmp_flag: 1
chroma_subsampling: 3
orientation: 1
width: 256
height: 256
bit_depth: 8
colour_primaries: 2
transfer_characteristics: 2
matrix_coefficients: 6
main_item_code_config size: 4
icc_data size: 672
main_item_data offset: 717, size: 1003
exif_data offset: 1720, size: 314
xmp_data offset: 2034, size: 4276
"#;
const DUMP4: &str = r#"Box: mini -----
size: 19229   (header size: 8)
version: 0
explicit_codec_types_flag: 0
float_flag: 0
full_range_flag: 1
alpha_flag: 0
explicit_cicp_flag: 0
hdr_flag: 0
icc_flag: 0
exif_flag: 0
xmp_flag: 0
chroma_subsampling: 1
orientation: 1
width: 256
height: 256
chroma_is_horizontally_centered: 0
chroma_is_vertically_centered: 0
bit_depth: 8
colour_primaries: 1
transfer_characteristics: 13
matrix_coefficients: 6
main_item_code_config size: 113
main_item_data offset: 147, size: 19098
"#;

fn check(m: &MiniImage<'_>, width: u32, height: u32, depth: u8, values: [u16; 3]) {
    assert_eq!((m.width, m.height, m.depth), (width, height, depth));
    assert!(m.color.full_range);
    assert_eq!(
        [m.color.primaries, m.color.transfer, m.color.matrix],
        values
    );
    if m.av1 {
        assert_eq!(m.main.config, AV1);
    }
}

#[test]
fn mini_file() {
    let m = MiniImage::parse(SAMPLE).unwrap();
    check(&m, 256, 256, 8, [1, 13, 6]);
    assert_eq!(dump(SAMPLE).unwrap(), format!("{DUMP0}{DUMP1}"));
    assert_eq!(m.encode().unwrap(), SAMPLE);
}

#[test]
fn mini_write() {
    let m = MiniImage::new(*b"avif", (256, 256), 3, 8, AV1, &[0xab; 10]).unwrap();
    let file = m.encode().unwrap();
    let p = MiniImage::parse(&file).unwrap();
    check(&p, 256, 256, 8, [1, 13, 6]);
    assert!(p.icc.is_empty() && p.exif.is_empty() && p.xmp.is_empty());
    assert_eq!(p.main.packet, [0xab; 10]);
    assert_eq!(p.orientation, 1);
}

#[test]
fn mini_alpha_icc() {
    let mut m = MiniImage::new(*b"avif", (256, 256), 3, 8, AV1, &[0xaa; 50]).unwrap();
    m.set_alpha(AV1, &[0xbb; 30], false);
    m.icc = &[0xcc; 100];
    m.color.primaries = 2;
    m.color.transfer = 2;
    let file = m.encode().unwrap();
    let p = MiniImage::parse(&file).unwrap();
    check(&p, 256, 256, 8, [2, 2, 6]);
    assert!(!p.explicit_cicp && !p.premultiplied);
    assert_eq!(p.icc, m.icc);
    assert_eq!(p.main.packet, m.main.packet);
    let alpha = p.alpha.unwrap();
    assert_eq!(alpha.config, AV1);
    assert_eq!(alpha.packet, [0xbb; 30]);
}

#[test]
fn mini_exif_xmp() {
    let mut m = MiniImage::new(*b"avif", (320, 240), 1, 10, AV1, &[0xaa; 100]).unwrap();
    m.centered = [true, false];
    m.icc = &[0xdd; 200];
    m.exif = &[0xee; 80];
    m.xmp = &[0xff; 150];
    m.color = Nclx {
        primaries: 9,
        transfer: 16,
        matrix: 9,
        full_range: true,
    };
    let file = m.encode().unwrap();
    let p = MiniImage::parse(&file).unwrap();
    check(&p, 320, 240, 10, [9, 16, 9]);
    assert!(p.explicit_cicp && !p.compressed_metadata);
    assert_eq!(p.centered, m.centered);
    assert_eq!(
        (p.icc, p.main.packet, p.exif, p.xmp),
        (m.icc, m.main.packet, m.exif, m.xmp)
    );
}

#[test]
fn mini_small_orientation() {
    let mut m = MiniImage::new(*b"avif", (64, 48), 1, 8, AV1, &[0x42; 20]).unwrap();
    m.centered = [true, true];
    m.orientation = 3;
    let file = m.encode().unwrap();
    let p = MiniImage::parse(&file).unwrap();
    check(&p, 64, 48, 8, [1, 13, 6]);
    assert_eq!(p.orientation, 3);
    assert_eq!(p.centered, m.centered);
    assert_eq!(p.main.packet, m.main.packet);
    assert!(p.planar_decode_input().is_err());
}

fn fixture(name: &str, expected: &str, values: [u16; 3]) {
    let path = std::path::PathBuf::from(std::env::var_os("LIBHEIF_TESTS").unwrap());
    let data = std::fs::read(path.join("data").join(name)).unwrap();
    let m = MiniImage::parse(&data).unwrap();
    check(&m, 256, 256, 8, values);
    let out = dump(&data).unwrap();
    assert_eq!(&out[out.find("Box: mini").unwrap()..], expected);
    let file = m.encode().unwrap();
    let copy = MiniImage::parse(&file).unwrap();
    assert_eq!(
        (
            copy.main.config,
            copy.main.packet,
            copy.icc,
            copy.exif,
            copy.xmp
        ),
        (m.main.config, m.main.packet, m.icc, m.exif, m.xmp)
    );
}

#[test]
#[ignore = "requires LIBHEIF_TESTS from 1.23.7"]
fn mini_upstream_alpha() {
    fixture("simple_osm_tile_alpha.avif", DUMP2, [2, 2, 6]);
}
#[test]
#[ignore = "requires LIBHEIF_TESTS from 1.23.7"]
fn mini_upstream_metadata() {
    fixture("simple_osm_tile_meta.avif", DUMP3, [2, 2, 6]);
}
#[test]
#[ignore = "requires LIBHEIF_TESTS from 1.23.7"]
fn mini_upstream_heic() {
    fixture("lightning_mini.heif", DUMP4, [1, 13, 6]);
}

fn orient(props: &[(&[u8; 4], u8)]) -> u8 {
    orientation(
        props
            .iter()
            .map(|(kind, n)| (**kind, std::slice::from_ref(n))),
    )
    .unwrap()
}

#[test]
fn mini_single_transform() {
    assert_eq!(orient(&[]), 1);
    assert_eq!(orient(&[(b"ispe", 0)]), 1);
    for (n, expected) in [1, 8, 3, 6].into_iter().enumerate() {
        assert_eq!(orient(&[(b"irot", n as u8)]), expected);
    }
    assert_eq!(orient(&[(b"imir", 1)]), 2);
    assert_eq!(orient(&[(b"imir", 0)]), 4);
}

#[test]
fn mini_rotate_then_mirror() {
    for (r, m, expected) in [(3, 1, 5), (3, 0, 7), (2, 1, 4), (2, 0, 2), (1, 1, 7)] {
        assert_eq!(orient(&[(b"irot", r), (b"imir", m)]), expected);
    }
}

#[test]
fn mini_mirror_then_rotate() {
    for (m, r, expected) in [(1, 3, 7), (1, 2, 4), (0, 3, 5), (0, 1, 7)] {
        assert_eq!(orient(&[(b"imir", m), (b"irot", r)]), expected);
    }
}

#[test]
fn mini_unrelated_properties() {
    assert_eq!(
        orient(&[
            (b"ispe", 0),
            (b"irot", 3),
            (b"ispe", 0),
            (b"imir", 1),
            (b"ispe", 0)
        ]),
        5
    );
}
