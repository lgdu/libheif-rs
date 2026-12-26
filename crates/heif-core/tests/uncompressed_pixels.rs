// SPDX-License-Identifier: LGPL-3.0-or-later
//! Regression cases corresponding to libheif 1.23.7 uncompressed_encode.cc.
//! The larger original colour charts run in benchmarks/sequence/uncompressed_pixels.rs.
use heif_core::uncompressed::{Component, Image, Interleave, Layout, Sampling, kind};

#[test]
fn builtin_uncompressed_available() {
    assert_eq!(Image::codec_name(*b"unci"), Some("builtin"));
    assert_eq!(Image::codec_name(*b"uncv"), Some("builtin"));
    assert_eq!(Image::codec_name(*b"av01"), None);
}

#[test]
fn interleaved_word_depth_and_import() {
    for alpha in [false, true] {
        for little in [false, true] {
            let stride = 64 * 2 * (3 + usize::from(alpha));
            let data = vec![0; stride * 64];
            for bits in 1..=8 {
                assert!(Image::from_rgb16(64, 64, alpha, bits, little, stride, &data).is_err());
            }
            assert!(Image::from_rgb16(64, 64, alpha, 9, little, stride, &data).is_ok());
            for depth in [9, 10, 12, 13, 16] {
                let mut data = Vec::new();
                let max = ((1u32 << depth) - 1) as u16;
                let rgb = [max - 1, 0, max, max / 2];
                for &v in &rgb[..3 + usize::from(alpha)] {
                    let bytes = if little {
                        v.to_le_bytes()
                    } else {
                        v.to_be_bytes()
                    };
                    data.extend_from_slice(&bytes);
                }
                let image =
                    Image::from_rgb16(1, 1, alpha, depth, little, data.len(), &data).unwrap();
                assert_eq!(image.planes.len(), 3 + usize::from(alpha));
                for (p, v) in image.planes.iter().zip(rgb) {
                    assert_eq!(p, &v.to_le_bytes());
                }
                assert_eq!(Image::decode(&image.encode().unwrap()).unwrap(), image);
            }
        }
    }
    assert!(Image::from_rgb16(1, 1, false, 9, true, 6, &[0, 2, 0, 0, 0, 0]).is_err());
    assert!(Image::from_rgb16(1, 1, true, 10, false, 8, &[0; 7]).is_err());
    assert!(Image::from_rgb8(1, 2, false, 2, &[0; 8]).is_err());
    assert!(Image::from_rgb8(1, 2, false, usize::MAX, &[]).is_err());
    let img = Image::from_rgb8(1, 2, false, 4, &[1, 2, 3, 99, 4, 5, 6]).unwrap();
    assert_eq!(img.to_rgb8_interleaved().unwrap(), [1, 2, 3, 4, 5, 6]);
}

#[test]
fn reject_oversized_alpha_before_encoding() {
    let mut image = Layout::new(
        vec![
            Component::unsigned(kind::Y, 8),
            Component::unsigned(kind::ALPHA, 8),
        ],
        Interleave::Component,
    )
    .blank(2, 2)
    .unwrap();
    image.planes[1] = vec![0; 256 * 256];
    assert!(image.encode().is_err());
    assert!(image.padded_plane(0).is_err());
}

#[test]
fn tiled_prototype_requires_storage() {
    for layout in [
        Layout::rgb(8, false),
        Layout::rgb(8, true),
        Layout::rgb(16, false),
        Layout::rgb(16, true),
        Layout::yuv(8, Sampling::Yuv420),
    ] {
        let mut tile = layout.blank(16, 16).unwrap();
        let grid = tile.blank_tiled(2, 2).unwrap();
        assert_eq!((grid.width, grid.height), (32, 32));
        tile.planes.clear();
        assert!(tile.blank_tiled(2, 2).is_err());
    }
}

#[test]
fn tile_layout_must_match_before_writing_any_pixel() {
    let layout = Layout::yuv(8, Sampling::Yuv420);
    let mut tile = layout.blank(16, 16).unwrap();
    let mut grid = tile.blank_tiled(2, 2).unwrap();
    let empty = grid.clone();
    assert!(tile.replace_plane(1, vec![0; 200 * 200]).is_err());
    assert!(tile.replace_plane(3, vec![0; 64]).is_err());
    let mut damaged = tile.clone();
    damaged.planes[0].fill(255);
    damaged.planes[2].pop();
    for wrong in [
        damaged,
        Layout::yuv(8, Sampling::Full).blank(16, 16).unwrap(),
        Layout::mono(8).blank(16, 16).unwrap(),
        layout.blank(8, 8).unwrap(),
    ] {
        assert!(grid.set_tile(0, 0, &wrong).is_err());
        assert_eq!(grid, empty);
    }
    assert!(grid.set_tile(2, 0, &tile).is_err());
    assert!(grid.set_tile(0, 2, &tile).is_err());
    for row in 0..2 {
        for col in 0..2 {
            let index = (2 * row + col) as u8;
            tile.replace_plane(1, vec![0x10 + index; 64]).unwrap();
            tile.replace_plane(2, vec![0xa0 + index; 64]).unwrap();
            grid.set_tile(col, row, &tile).unwrap();
        }
    }
    let img = Image::decode(&grid.encode().unwrap()).unwrap();
    for (index, base) in [(1, 0x10), (2, 0xa0)] {
        for (n, value) in img.planes[index].iter().enumerate() {
            assert_eq!(*value, base + (n / 128 * 2 + n % 16 / 8) as u8);
        }
    }

    let mut tile = Layout::rgb(8, false).blank(16, 16).unwrap();
    let mut grid = tile.blank_tiled(2, 2).unwrap();
    tile.layout.interleave = Interleave::Component;
    assert!(grid.set_tile(0, 0, &tile).is_err());
    assert!(Image::from_rgb8(16, 16, false, 48, &[0; 2 * 2 * 3]).is_err());
    tile.layout.interleave = Interleave::Pixel;
    for p in &mut tile.planes {
        p.truncate(2 * 2);
    }
    assert!(grid.set_tile(0, 0, &tile).is_err());
}

#[test]
fn padded_stride_and_rgb_conversion() {
    for (w, depth, expected) in [(30, 8, 64), (16, 16, 128), (128, 8, 128), (512, 8, 576)] {
        let mut yuv = Layout::yuv(depth, Sampling::Yuv420).blank(w, 2).unwrap();
        let bytes = depth as usize / 8;
        for p in &mut yuv.planes[1..] {
            for s in p.chunks_exact_mut(bytes) {
                s[bytes - 1] = 128;
            }
        }
        yuv.planes[0][bytes - 1] = 100;
        let (stride, data) = yuv.padded_plane(0).unwrap();
        assert_eq!(stride, expected);
        assert_eq!(data.len(), 2 * expected);
        assert_eq!(data[bytes - 1], 100);
        assert!(yuv.padded_plane(3).is_err());
        assert_eq!(
            &yuv.to_rgb8_interleaved().unwrap()[..6],
            &[100, 100, 100, 0, 0, 0]
        );
        if depth == 16 {
            assert_eq!(&yuv.to_rgb16_le().unwrap()[..6], &[0, 100, 0, 100, 0, 100]);
        }
    }
}
