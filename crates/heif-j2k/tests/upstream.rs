// SPDX-License-Identifier: MIT
// Adapted from libheif v1.23.7 tests/{ffmpeg_decode_bitdepth,encode_htj2k,
// encode_jpeg2000,test_utils,jpeg2000_openjpeg_grid_limit,jpeg2000_signed_components}.cc
/*
  MIT License

  Copyright (c) 2023 Brad Hards <bradh@frogmouth.net>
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
use heif_core::{
    ItemError, PrimaryItem,
    uncompressed::{Image, Layout, Sampling},
};
use heif_j2k::{DecoderBackend::*, *};
use std::{env, fs, path::PathBuf};

fn fixture(file: &str) -> Vec<u8> {
    fs::read(
        PathBuf::from(env::var_os("P1110_FIXTURES").expect("run the P11.10 fixture script"))
            .join(file),
    )
    .unwrap()
}

#[cfg(any(feature = "ffmpeg", feature = "openjph"))]
fn export(name: &str, data: &[u8], rust: &Image, upstream: &Image) {
    if let Some(dst) = env::var_os("P1110_OUTPUT") {
        let dir = PathBuf::from(dst);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(name), data).unwrap();
        for (source, image) in [("rust", rust), ("upstream", upstream)] {
            fs::write(
                dir.join(format!("{name}.{source}.raw")),
                image.planes.concat(),
            )
            .unwrap();
        }
    }
}

fn pattern(depth: u16, mono: bool) -> Image {
    let layout = if mono {
        Layout::mono(depth)
    } else {
        Layout::yuv(depth, Sampling::Full)
    };
    let mut image = layout.blank(64, 48).unwrap();
    let mask = (1u32 << depth) - 1;
    let len = layout.components[0].bytes();
    for plane in &mut image.planes {
        for (index, sample) in plane.chunks_exact_mut(len).enumerate() {
            let (x, y) = (index as u32 % 64, index as u32 / 64);
            let value = match index {
                0 => mask,
                1 => 0,
                _ => (x * 37 + y * 101 + x * y) & mask,
            };
            sample.copy_from_slice(&value.to_le_bytes()[..len]);
        }
    }
    image
}

fn verify_pattern(file: &[u8], image: &Image, backend: DecoderBackend) -> Image {
    let depth = image.layout.components[0].depth;
    let item = PrimaryItem::parse(file).unwrap();
    assert_eq!(
        u16::from(Codestream::parse(&item.data).unwrap().depth),
        depth
    );
    let got = decode_native_with_backend(file, backend, DecodeLimits::default()).unwrap();
    assert_eq!((got.width, got.height), (64, 48));
    assert_eq!(got.layout.components, image.layout.components);
    assert_eq!(got.planes.len(), image.planes.len());
    for (i, (plane, expected)) in got.planes.iter().zip(&image.planes).enumerate() {
        assert_eq!(got.layout.dimensions(i, 64, 48).unwrap(), (64, 48));
        assert_eq!(plane.len(), expected.len());
        assert_eq!(
            plane.iter().zip(expected).position(|(a, b)| a != b),
            None,
            "{backend:?} {depth} bit channel {i}"
        );
    }
    if depth == 16 {
        assert!(matches!(
            decode_planar_with_backend(file, backend),
            Err(Error::Container(ItemError::Unsupported(_)))
        ));
    } else {
        assert_eq!(
            decode_planar_with_backend(file, backend).unwrap().bytes,
            got.planes.concat()
        );
    }
    got
}

#[test]
fn native_precision_round_trips() {
    for mono in [true, false] {
        for depth in [8, 10, 12, 16] {
            let image = pattern(depth, mono);
            let file = encode_native(&image, Encoder::default()).unwrap();
            for info in available_decoders() {
                verify_pattern(&file, &image, info.backend);
            }
        }
    }
}

#[test]
fn native_layout_and_limits() {
    let mut image = pattern(16, false);
    image.planes[1].pop();
    assert!(encode_native(&image, Encoder::default()).is_err());
    let mut image = pattern(16, false);
    image.layout.components[1].depth = 12;
    assert!(encode_native(&image, Encoder::default()).is_err());
    let file = encode_native(&pattern(10, false), Encoder::default()).unwrap();
    let header_cost = 8192 + 3 * 1088;
    let limits = |n| DecodeLimits {
        max_tiles: 1,
        max_tile_header_bytes: n,
    };
    assert!(matches!(
        decode_planar_with_limits(&file, OpenJpeg, limits(header_cost - 1)),
        Err(Error::Container(ItemError::Limit))
    ));
    let output = decode_planar_with_limits(&file, OpenJpeg, limits(header_cost)).unwrap();
    assert_eq!(output.format, Format::I444p10);
}

#[cfg(feature = "ffmpeg")]
#[test]
#[ignore = "requires libheif 1.23.7 ffmpeg_decode_bitdepth output"]
fn upstream_p1110_precision() {
    for (mono, prefix) in [(true, "mono"), (false, "yuv444_")] {
        for depth in [8, 10, 12, 16] {
            let name = format!("ffmpeg_j2k_{prefix}{depth}.heif");
            let image = pattern(depth, mono);
            let source = fixture(&name);
            let upstream = verify_pattern(&source, &image, Ffmpeg);
            let file = encode_native(&image, Encoder::default()).unwrap();
            let rust = verify_pattern(&file, &image, Ffmpeg);
            export(&name, &file, &rust, &upstream);
        }
    }
}

fn rgb_chart() -> Image {
    let mut image = Layout::rgb(8, false).blank(1024, 768).unwrap();
    let colors = [
        [1, 255, 2],
        [4, 5, 255],
        [255, 6, 7],
        [8, 9, 255],
        [253, 10, 11],
        [13, 252, 12],
    ];
    for (c, plane) in image.planes.iter_mut().enumerate() {
        for (pos, v) in plane.iter_mut().enumerate() {
            let (x, y) = (pos % 1024, pos / 1024);
            let index =
                usize::from(y >= 384) * 3 + usize::from(x >= 1024 / 3) + usize::from(x >= 2048 / 3);
            *v = colors[index][c];
        }
    }
    image
}

fn encode_chart(image: &Image, ht: bool, lossless: bool) -> Vec<u8> {
    let encoder = if ht {
        Encoder::OpenJph(HtOptions {
            lossless,
            ..HtOptions::default()
        })
    } else {
        Encoder::OpenJpeg(if lossless {
            EncodeMode::Lossless
        } else {
            EncodeMode::Lossy(70)
        })
    };
    let file = encode_native(image, encoder).unwrap();
    let item = PrimaryItem::parse(&file).unwrap();
    assert!(!item.has_transform);
    let info = Codestream::parse(&item.data).unwrap();
    assert_eq!(
        (info.width, info.height, info.depth, info.chroma),
        (1024, 768, 8, 3)
    );
    assert_eq!((info.high_throughput, info.reversible), (ht, lossless));
    file
}

#[test]
fn rgb_chart_lossy_and_lossless() {
    let image = rgb_chart();
    for &ht in [false, true]
        .iter()
        .take(if cfg!(feature = "openjph") { 2 } else { 1 })
    {
        for lossless in [true, false] {
            let file = encode_chart(&image, ht, lossless);
            let got = decode_planar(&file).unwrap();
            assert_eq!(got.format, Format::I444);
            if lossless {
                let expected = heif_pixels::packed_to_i444(
                    &image.to_rgb8_interleaved().unwrap(),
                    1024,
                    768,
                    false,
                )
                .unwrap();
                assert!(got.bytes == expected);
            }
        }
    }
}

#[cfg(feature = "openjph")]
#[test]
#[ignore = "requires libheif 1.23.7 encode_{htj2k,jpeg2000} output"]
fn upstream_p1110_encode_chart() {
    let image = rgb_chart();
    for (ht, codec) in [(false, "j2k"), (true, "htj2k")] {
        for (lossless, mode) in [(true, "lossless"), (false, "lossy")] {
            let name = format!("encode_{codec}_rgb_{mode}.heif");
            let source = fixture(&name);
            let file = encode_chart(&image, ht, lossless);
            let read = |data: &[u8]| {
                decode_native_with_backend(data, OpenJpeg, DecodeLimits::default()).unwrap()
            };
            let upstream = read(&source);
            let rust = read(&file);
            export(&name, &file, &rust, &upstream);
            assert_eq!(rust.layout, upstream.layout);
            assert!(rust.planes == upstream.planes, "{name} decoded pixels");
            assert!(
                PrimaryItem::parse(&file).unwrap().data
                    == PrimaryItem::parse(&source).unwrap().data,
                "{name} codestream"
            );
        }
    }
}

#[test]
#[ignore = "requires libheif 1.23.7 jpeg2000_openjpeg_grid_limit inputs"]
fn upstream_p1110_grid() {
    let read = |i| fixture(&format!("jpeg2000_openjpeg_grid_limit/{i:03}.heif"));
    let failing = |i, backend, max_tiles, max_tile_header_bytes| {
        let file = read(i);
        let _ = PrimaryItem::parse(&file).unwrap();
        decode_planar_with_limits(
            &file,
            backend,
            DecodeLimits {
                max_tiles,
                max_tile_header_bytes,
            },
        )
        .unwrap_err()
    };
    assert!(matches!(
        failing(0, OpenJpeg, 0, 0),
        Error::Container(ItemError::Limit)
    ));
    assert!(matches!(
        failing(1, OpenJpeg, 0, 0),
        Error::Container(ItemError::Invalid("JPEG 2000 tile count"))
    ));
    assert!(matches!(
        failing(2, OpenJpeg, 4, 0),
        Error::Container(ItemError::Limit)
    ));
    assert!(matches!(
        failing(3, OpenJpeg, 0, 64 * 1024),
        Error::Container(ItemError::Limit)
    ));
    assert!(matches!(
        failing(4, OpenJpeg, 0, 0),
        Error::Decode(OpenJpeg)
    ));
    for (i, d) in available_decoders().enumerate() {
        assert!(matches!(
            failing(5 + i, d.backend, 0, 0),
            Error::Container(ItemError::Invalid("JPEG 2000 codestream"))
        ));
    }
}

#[test]
#[ignore = "requires libheif 1.23.7 jpeg2000_signed_components inputs"]
fn upstream_p1110_signed() {
    let read = |i| fixture(&format!("jpeg2000_signed_components/{i:03}.heif"));
    for d in available_decoders() {
        let valid = decode_planar_with_backend(&read(0), d.backend).unwrap();
        assert_eq!(
            (valid.width, valid.height, valid.format),
            (32, 32, Format::I444p10)
        );
        assert!(
            valid
                .bytes
                .chunks_exact(2)
                .all(|b| u16::from_le_bytes([b[0], b[1]]) <= 1023)
        );
        assert!(matches!(
            decode_planar_with_backend(&read(1), d.backend),
            Err(Error::Container(ItemError::Unsupported(_)))
        ));
    }
}
