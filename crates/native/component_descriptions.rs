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
// Ported from libheif 1.23.7 tests/component_descriptions.cc.
use crate::codec;
use heif_core::{
    ImageIndex, grid_crop,
    mini::MiniImage,
    uncompressed::{SampleFormat, kind},
};
use std::{fs, path::PathBuf};

pub fn check(name: &str, chroma: u8, alpha: bool, stored: (u32, u32), display: (u32, u32)) {
    let path = PathBuf::from(std::env::var_os("LIBHEIF_TESTS").expect("set LIBHEIF_TESTS"));
    let bytes = fs::read(path.join("data").join(name)).unwrap();
    let expanded;
    let data = if bytes.get(8..12) == Some(b"mif3") {
        let mini = MiniImage::parse(&bytes).unwrap();
        assert_eq!((mini.width, mini.height), stored);
        assert_eq!(mini.chroma, chroma);
        assert_eq!(mini.depth, 8);
        let native = mini.component_descriptions().unwrap();
        expanded = mini.planar_decode_input().unwrap();
        let index = ImageIndex::parse(&expanded).unwrap();
        assert_eq!(
            native,
            index.component_descriptions(index.primary_id()).unwrap()
        );
        // Missing required bytes must fail even with a valid outer box length.
        let mut short = bytes[..bytes.len() - 1].to_vec();
        short[16..20].copy_from_slice(&((bytes.len() - 17) as u32).to_be_bytes());
        assert!(MiniImage::parse(&short).is_err());
        &expanded
    } else {
        &bytes
    };
    let index = ImageIndex::parse(data).unwrap();
    let item = index.primary().unwrap();
    assert_eq!((item.width, item.height), stored);
    assert_eq!(index.alpha_image_id(item.id).unwrap().is_some(), alpha);
    if stored != display {
        let (_, _, w, h) =
            grid_crop(item.width, item.height, item.clean_aperture.unwrap()).unwrap();
        assert_eq!((w, h), display);
    }
    let handle = index.component_descriptions(item.id).unwrap();
    let mut expected = vec![kind::Y, kind::CB, kind::CR];
    if alpha {
        expected.push(kind::ALPHA);
    }
    assert_eq!(handle.entries.len(), expected.len());
    for (i, c) in handle.entries.iter().enumerate() {
        assert_eq!(c.id, i as u32 + 1);
        assert_eq!(c.kind, expected[i]);
        assert_eq!(c.depth, 8);
        assert_eq!(c.format, SampleFormat::Unsigned);
    }
    let (image, decoded) = if alpha {
        let a = codec::decode_planar_with_alpha(data).unwrap();
        assert_eq!(a.alpha.len(), (display.0 * display.1) as usize);
        let descriptions = a.component_descriptions().unwrap();
        (a.color, descriptions)
    } else {
        let image = codec::decode_planar(data).unwrap();
        let descriptions = image.component_descriptions().unwrap();
        (image, descriptions)
    };
    image.validate().unwrap();
    assert_eq!((image.width, image.height), display);
    assert_eq!(image.format.chroma_id(), chroma);
    assert_eq!(decoded.entries.len(), handle.entries.len());
    for (a, b) in decoded.entries.iter().zip(&handle.entries) {
        // The decoder applies clap. Storage dimensions can therefore differ.
        assert_eq!(
            (a.id, a.channel, a.kind, a.depth, a.format),
            (b.id, b.channel, b.kind, b.depth, b.format)
        );
    }
}
