// SPDX-License-Identifier: MIT
/*
  libheif unit tests for component-description ID consistency between
  heif_image_handle (pre-decode) and heif_image (post-decode).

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
// Ported from libheif 1.23.7 tests/component_descriptions.cc#L102.
use heif_core::{
    ImageIndex,
    uncompressed::{BayerPattern, Component, Image, Interleave, Layout, Site, kind},
};

fn rggb() -> Image {
    let mut layout = Layout::new(
        vec![Component::unsigned(kind::FILTER_ARRAY, 8)],
        Interleave::Component,
    );
    layout.pattern = Some(BayerPattern {
        width: 2,
        height: 2,
        sites: [kind::RED, kind::GREEN, kind::GREEN, kind::BLUE]
            .map(|kind| Site {
                kind,
                gain_bits: 1f32.to_bits(),
            })
            .to_vec(),
    });
    let mut image = layout.blank(8, 8).unwrap();
    for y in 0..8 {
        for x in 0..8 {
            image.planes[0][y * 8 + x] = (x * 31 + y * 17) as u8;
        }
    }
    image
}

fn check(data: &[u8]) {
    let index = ImageIndex::parse(data).unwrap();
    let handle = index.component_descriptions(index.primary_id()).unwrap();
    assert_eq!(handle.entries.len(), 4);
    assert_eq!(handle.site_ids, [2, 3, 3, 4]);
    for (i, c) in handle.entries.iter().enumerate() {
        assert_eq!(c.id, i as u32 + 1);
        assert_eq!(
            c.kind,
            [kind::FILTER_ARRAY, kind::RED, kind::GREEN, kind::BLUE][i]
        );
    }
    assert_eq!(handle.entries[0].depth, 8);
    let decoded = Image::decode(data).unwrap();
    assert_eq!(decoded.component_descriptions().unwrap(), handle);
    assert_eq!(decoded.planes, rggb().planes);
}

#[test]
fn cpat_handle_and_decoded_image_agree_on_component_ids() {
    check(&rggb().encode().unwrap());
}

#[test]
#[ignore = "requires cpat_rggb.heif written by libheif 1.23.7"]
fn upstream_unc_cpat_rggb() {
    let path =
        std::path::PathBuf::from(std::env::var_os("UNC_FIXTURES").expect("set UNC_FIXTURES"));
    check(&std::fs::read(path.join("cpat_rggb.heif")).unwrap());
}

#[test]
fn mini_native_components_and_payload_bounds() {
    use heif_core::mini::MiniImage;
    // 2x2 8-bit 4:4:4 AV1, four bytes of av1C and a single opaque packet
    // byte. Component queries do not require a decodable AV1 bitstream.
    let mut bytes =
        *b"\0\0\0\x10ftypmif3avif\0\0\0\x14mini\x08\x18\x01\x02\x20\0\0\x81\x20\0\0\x12";
    let mini = MiniImage::parse(&bytes).unwrap();
    assert_eq!(
        (mini.width, mini.height, mini.chroma, mini.depth),
        (2, 2, 3, 8)
    );
    let native = mini.component_descriptions().unwrap();
    assert_eq!(native.entries.len(), 3);
    let file = mini.planar_decode_input().unwrap();
    let index = ImageIndex::parse(&file).unwrap();
    assert_eq!(
        native,
        index.component_descriptions(index.primary_id()).unwrap()
    );
    assert_eq!(index.primary().unwrap().data.as_ref(), [0x12]);
    for len in 24..bytes.len() {
        bytes[19] = (len - 16) as u8;
        assert!(MiniImage::parse(&bytes[..len]).is_err());
    }
    bytes[19] = 20;
    for flag in [0x80, 0x20, 0x10, 0x01] {
        bytes[24] = 8 | flag;
        assert!(MiniImage::parse(&bytes).is_err());
    }
}
