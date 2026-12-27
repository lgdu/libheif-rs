// SPDX-License-Identifier: LGPL-3.0-or-later
/*
  MIT License

  Copyright (c) 2026 Dirk Farin <dirk.farin@gmail.com>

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
//! Port of libheif 1.23.7 tests/hevc_brands.cc.
use heif_core::{
    FileType, Nclx, SequenceConfig, SequencePlays, SequenceWriter, SingleImage, mux_grid,
};

type Case = (u8, u16, &'static [u8; 4], &'static [u8; 4], bool);
const PROFILES: &[Case] = &[
    (1, 0b000000000, b"heic", b"hevc", true),   // Main
    (3, 0b000000000, b"heic", b"hevc", true),   // Main Still Picture
    (2, 0b000000000, b"heix", b"hevx", true),   // Main 10
    (4, 0b111110100, b"heix", b"hevx", true),   // Main Intra
    (4, 0b110110101, b"heix", b"hevx", true),   // Main 10 Intra
    (4, 0b110100100, b"heix", b"hevx", true),   // Main 4:2:2 10 Intra
    (4, 0b111000001, b"heix", b"hevx", true),   // Main 4:4:4
    (4, 0b110000001, b"heix", b"hevx", true),   // Main 4:4:4 10
    (4, 0b110000100, b"heix", b"hevx", true),   // Main 4:4:4 10 Intra
    (4, 0b111000110, b"heix", b"hevx", true),   // Main 4:4:4 Still Picture
    (4, 0b111111001, b"heix", b"hevx", true),   // Monochrome
    (4, 0b110111001, b"heix", b"hevx", true),   // Monochrome 10
    (4, 0b111000101, b"heix", b"hevx", true),   // Main 4:4:4 Intra
    (4, 0b110100001, b"heix", b"hevx", true),   // Main 4:2:2 10
    (4, 0b100110001, b"heix", b"hevx", false),  // Main 12
    (4, 0b100110100, b"heix", b"hevx", false),  // Main 12 Intra
    (4, 0b100100001, b"heix", b"hevx", false),  // Main 4:2:2 12
    (4, 0b100000100, b"heix", b"hevx", false),  // Main 4:4:4 12 Intra
    (4, 0b000000100, b"heix", b"hevx", false),  // Main 4:4:4 16 Intra
    (4, 0b000000110, b"heix", b"hevx", false),  // Main 4:4:4 16 Still Picture
    (4, 0b100111001, b"heix", b"hevx", false),  // Monochrome 12
    (4, 0b000111001, b"heix", b"hevx", false),  // Monochrome 16
    (5, 0b000000100, b"mif1", b"msf1", false),  // High Throughput 4:4:4 16 Intra
    (9, 0b111110001, b"mif1", b"msf1", false),  // Screen-Extended Main
    (9, 0b110000001, b"mif1", b"msf1", false),  // Screen-Extended Main 4:4:4 10
    (11, 0b111000001, b"mif1", b"msf1", false), // Screen-Extended High Throughput 4:4:4
];

// As in the upstream test, mutate just hvcC. The muxers do not need to
// decode or generate a stream in each of the 26 profiles.
fn config(id: u8, constraints: u16) -> [u8; 23] {
    let mut header = [0u8; 23];
    header[0] = 1;
    header[1] = id;
    header[2..6].copy_from_slice(&(1u32 << (31 - id)).to_be_bytes());
    header[6..8].copy_from_slice(&(0x9000 | (constraints << 3)).to_be_bytes());
    header[16..].copy_from_slice(&[0xfd, 0xf8, 0xf8, 0, 0, 15, 3]);
    header
}

fn tile(id: u8, flags: u16) -> Vec<u8> {
    SingleImage::Heic {
        config: config(id, flags),
        parameters: [&[64, 1, 128], &[66, 1, 128], &[68, 1, 128]],
        nals: &[&[38, 1, 128]],
        padded_size: (64, 64),
    }
    .mux_planar(64, 64, 8, 1)
    .unwrap()
}

fn check_image(file: &[u8], major: &[u8; 4], miaf: bool) {
    let ty = FileType::parse(file).unwrap();
    let has = |brand| ty.compatible_brands().any(|b| &b == brand);
    assert_eq!(&ty.major_brand, major);
    assert!(has(b"mif1"));
    assert_eq!(has(b"heic"), major == b"heic");
    assert_eq!(has(b"heix"), major == b"heix");
    assert_eq!(has(b"miaf"), miaf);
}

#[test]
fn still_brands_follow_hvcc() {
    for &(id, flags, major, _, miaf) in PROFILES {
        check_image(&tile(id, flags), major, miaf);
    }
}

#[test]
fn grid_brands_follow_tiles() {
    for &(id, flags, major, _, miaf) in PROFILES {
        let tile = tile(id, flags);
        let grid = mux_grid(&[&tile, &tile], (128, 64)).unwrap();
        check_image(&grid, major, miaf);
    }
}

#[test]
fn sequence_brands_follow_hvcc() {
    let color = Nclx {
        primaries: 1,
        transfer: 13,
        matrix: 6,
        full_range: true,
    };
    for &(id, flags, _, major, _) in PROFILES {
        let mut cfg = config(id, flags).to_vec();
        for kind in 32..=34 {
            cfg.extend([kind | 0x80, 0, 1, 0, 3, kind << 1, 1, 128]);
        }
        let mut w = SequenceWriter::new(64, 64, 1, SequencePlays::Finite(1), color).unwrap();
        for _ in 0..2 {
            w.push_sample(&[0, 0, 0, 3, 38, 1, 128], 1, true).unwrap();
        }
        let file = w.finish(SequenceConfig::Heic(&cfg), None).unwrap();
        let ty = FileType::parse(&file).unwrap();
        assert_eq!(&ty.major_brand, major);
        for b in [b"msf1", b"hevc", b"hevx"] {
            assert_eq!(
                ty.compatible_brands().any(|v| &v == b),
                b == b"msf1" || b == major
            );
        }
    }
}

#[test]
fn keep_structural_brand_across_image_transforms() {
    use heif_core::{GridTransform::*, mux_image_with_transforms};
    let file =
        mux_image_with_transforms(&tile(9, 0b111110001), None, false, &[Mirror(1), Rotate(2)])
            .unwrap();
    check_image(&file, b"mif1", false);
}
