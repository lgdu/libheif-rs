// SPDX-License-Identifier: LGPL-3.0-or-later
//! libheif 1.23.7 tests/conversion.cc. Check the actual plane converter.
use super::*;

const MIXED: [[u16; 3]; 3] = [[8, 8, 16], [16, 8, 8], [8, 16, 8]];
fn rgb(bits: [u16; 3]) -> Layout {
    let mut l = Layout::rgb(8, false);
    for (c, d) in l.components.iter_mut().zip(bits) {
        c.depth = d;
    }
    l
}

#[test]
fn expand_rgb565_planes() {
    let mut img = rgb([5, 6, 5]).blank(3, 2).unwrap();
    for (i, p) in img.planes.iter_mut().flatten().enumerate() {
        *p = i as u8 + 1;
    }
    let out = img.to_sdr8().unwrap();
    assert_eq!(out.planes[0], [8, 16, 24, 33, 41, 49]);
    assert_eq!(out.planes[1], [28, 32, 36, 40, 44, 48]);
    assert_eq!(out.planes[2], [107, 115, 123, 132, 140, 148]);
}

#[test]
fn refuse_components_wider_than_words() {
    for bits in [32, 64, 128] {
        let ycc = Layout::yuv(bits, Sampling::Full).blank(4, 4).unwrap();
        let mono = Layout::mono(bits).blank(4, 4).unwrap();
        let rgb = Layout::rgb(bits, false).blank(4, 4).unwrap();
        assert!(ycc.layout.components[0].bytes() > 2);
        assert!(ycc.to_rgb8_interleaved().is_err());
        assert!(ycc.to_rgb16_le().is_err());
        assert!(rgb.to_bit_depth(16).is_err());
        assert!(rgb.to_sdr8().is_err());
        assert!(mono.mono_to_yuv420().is_err());
    }
}

#[test]
fn hdr_precision_is_bounded_before_shift() {
    let mut img = Layout::yuv(8, Sampling::Full).blank(4, 4).unwrap();
    for p in &mut img.planes {
        p.fill(0xab);
    }
    for depth in [9, 10, 16] {
        let out = img.to_bit_depth(depth).unwrap();
        let expected = (0xabu16 << (depth - 8)) | (0xabu16 >> (16 - depth));
        assert_eq!(out.layout.component_depths(true), (Some(depth), depth));
        for p in out.planes {
            assert_eq!(p, expected.to_le_bytes().repeat(16));
        }
    }
    for depth in [0, 17, 20, 24, 32] {
        assert!(img.to_bit_depth(depth).is_err());
    }
}

#[test]
fn uniform_and_maximum_channel_depths() {
    for l in [
        Layout::rgb(10, true),
        Layout::yuv(12, Sampling::Yuv420),
        Layout::mono(8),
    ] {
        let depth = l.components[0].depth;
        for alpha in [false, true] {
            assert_eq!(l.component_depths(alpha), (Some(depth), depth));
        }
    }
    for bits in MIXED {
        for alpha in [false, true] {
            assert_eq!(rgb(bits).component_depths(alpha), (None, 16));
        }
    }
    let mut ycc = Layout::yuv(8, Sampling::Yuv420);
    ycc.components[1].depth = 12;
    assert_eq!(ycc.component_depths(false), (None, 12));
    let mut l = Layout::rgb(8, true);
    l.components[3].depth = 16;
    assert_eq!(l.component_depths(false), (Some(8), 8));
    assert_eq!(l.component_depths(true), (None, 16));
    l.components.clear();
    assert_eq!(l.component_depths(false), (None, 0));
}

#[test]
fn mixed_depth_sdr_converts_each_plane() {
    for bits in MIXED {
        let mut img = rgb(bits).blank(8, 4).unwrap();
        for (p, b) in img.planes.iter_mut().zip(bits) {
            if b == 8 {
                p.fill(100);
            } else {
                *p = 0x6405u16.to_le_bytes().repeat(32);
            }
        }
        assert_eq!(img.to_rgb8_interleaved().unwrap(), vec![100; 96]);
        let out = img.to_sdr8().unwrap();
        assert_eq!(out.layout.component_depths(true), (Some(8), 8));
        assert_eq!(out.planes, vec![vec![100; 32]; 3]);
    }
}
