// SPDX-License-Identifier: LGPL-3.0-or-later
//! Assertions adapted from libheif v1.23.7 tests/uncompressed_*.cc.
//! Use benchmarks/sequence/capture-uncompressed.sh for in-memory fixtures.
use heif_core::{
    ItemError as Error,
    uncompressed::{GridReader, Image, SampleFormat, kind},
};
use std::{fs, path::PathBuf};

fn raw(name: &str) -> Vec<u8> {
    let root = PathBuf::from(
        std::env::var_os("UNC_FIXTURES").expect("set UNC_FIXTURES to captured upstream inputs"),
    );
    fs::read(root.join(name)).unwrap()
}
fn fixture(name: &str) -> Vec<u8> {
    raw(&format!("{name}.heif"))
}
fn input(name: &str, index: usize) -> Vec<u8> {
    fixture(&format!("{name}/{index:03}"))
}

#[test]
#[ignore = "libheif 1.23.7 in-memory fixtures"]
fn upstream_unc_grid_contract() {
    // uncompressed_grid_tile_mismatch.cc L391–506. Catch2 repeats each
    // layout 21 times. Read every call, including the duplicate inputs.
    let codes = [
        "",
        "pixel depth",
        "pixel depth",
        "pixel depth",
        "chroma format",
        "components",
        "components",
        "",
        "",
        "",
    ];
    for (case, code) in codes.into_iter().enumerate() {
        let original = input("grid_tile_mismatch", case * 21);
        for round in 0..21 {
            let data = input("grid_tile_mismatch", case * 21 + round);
            assert_eq!(original, data);
            let mut grid = GridReader::parse(&data).unwrap();
            assert_eq!(grid.dimensions(), (32, 16));
            assert_eq!(grid.tile_size(), (16, 16));
            assert_eq!(grid.tiling(), (if case >= 8 { 3 } else { 2 }, 1));
            if code.is_empty() {
                let image = grid.decode().unwrap();
                assert_eq!(image.layout.components[0].depth, 8);
                assert_eq!(image.planes.len(), if case == 7 { 4 } else { 1 });
                let pair = if case == 7 {
                    [0x40, 0x80]
                } else {
                    [0xaa, 0xbb]
                };
                for plane in &image.planes {
                    for row in plane.chunks_exact(32) {
                        assert_eq!(&row[..16], &[pair[0]; 16]);
                        assert_eq!(&row[16..], &[pair[1]; 16]);
                    }
                }
            } else {
                let Error::Invalid(s) = grid.decode().unwrap_err() else {
                    panic!("wrong error for {case}")
                };
                assert_eq!(s, format!("grid tile {code}"));
            }
        }
    }
}

#[test]
#[ignore = "libheif 1.23.7 in-memory fixtures"]
fn upstream_unc_grid_tile_order() {
    let file = |i| input("grid_tile_mismatch", 210 + i);
    let bytes = file(0);
    let mut grid = GridReader::parse(&bytes).unwrap();
    assert_eq!(grid.decode_tile(0, 0).unwrap().planes[0], [0xaa; 256]);
    assert_eq!(grid.decode_tile(1, 0).unwrap().planes[0], [0xbb; 256]);
    for (i, reason) in ["pixel depth", "chroma format", "components"]
        .into_iter()
        .enumerate()
    {
        for x in 0..2 {
            let bytes = file(i * 2 + 1 + x as usize);
            let mut grid = GridReader::parse(&bytes).unwrap();
            let first = grid.decode_tile(x, 0).unwrap();
            let Error::Invalid(s) = grid.decode_tile(1 - x, 0).unwrap_err() else {
                panic!("expected invalid tile")
            };
            assert_eq!(s, format!("grid tile {reason}"));
            assert_eq!(grid.decode_tile(x, 0).unwrap(), first);
        }
    }
    for i in 7..=8 {
        let bytes = file(i);
        let mut grid = GridReader::parse(&bytes).unwrap();
        if i == 8 {
            assert_eq!(
                grid.decode_tile(0, 0).unwrap().layout.components[0].depth,
                8
            );
        }
        assert_eq!(
            grid.decode_tile(1, 0),
            Err(Error::Invalid("grid tile pixel depth"))
        );
    }
    let bytes = file(9);
    let mut grid = GridReader::parse(&bytes).unwrap();
    for _ in 0..3 {
        let tile = grid.decode_tile(1, 0).unwrap();
        let image = grid.decode().unwrap();
        assert_eq!(&image.planes[0][16..32], &tile.planes[0][..16]);
    }
}

#[test]
#[ignore = "libheif 1.23.7 in-memory fixtures"]
fn upstream_unc_grid_wide_alpha() {
    use SampleFormat::*;
    let a = 1f64.to_le_bytes();
    let b = 0.5f64.to_le_bytes();
    for (index, format, left, right) in [
        (0, Unsigned, vec![0x12], vec![0x56]),
        (2, Unsigned, vec![0x34, 0x12], vec![0x78, 0x56]),
        (4, Unsigned, vec![4, 3, 2, 1], vec![0xf4, 0xf3, 0xf2, 0xf1]),
        (
            7,
            Unsigned,
            (1..=8).rev().collect(),
            (0xf1..=0xf8).rev().collect(),
        ),
        (10, Signed, vec![0x34, 0x12], vec![0x78, 0xf6]),
        (
            12,
            Float,
            1f32.to_le_bytes().to_vec(),
            0.5f32.to_le_bytes().to_vec(),
        ),
        (15, Float, a.to_vec(), b.to_vec()),
        (18, Complex, [a, b].concat(), [b, a].concat()),
    ] {
        for short in [false, true] {
            let bytes = input("grid_wide_alpha", index + usize::from(short));
            let mut grid = GridReader::parse(&bytes).unwrap();
            if short {
                assert!(grid.decode().is_err());
            }
            let decoded = grid.decode_recovering().unwrap();
            assert_eq!(decoded.alpha_without_opaque_value, format != Unsigned);
            assert_eq!(decoded.missing, if short { vec![(1, 0)] } else { vec![] });
            let image = decoded.image;
            assert_eq!((image.width, image.height), (32, 16));
            let alpha = &image.layout.components[3];
            assert_eq!(
                (alpha.kind, alpha.depth, alpha.format),
                (kind::ALPHA, left.len() as u16 * 8, format)
            );
            assert_eq!(image.planes[0][0], 0x40);
            if !short {
                assert_eq!(image.planes[0][16], 0x80);
            }
            let default = vec![if format == Unsigned { 255 } else { 0 }; left.len()];
            for (pos, value) in image.planes[3].chunks_exact(left.len()).enumerate() {
                let expected = if pos % 32 < 16 {
                    &left
                } else if short {
                    &default
                } else {
                    &right
                };
                assert_eq!(value, expected, "{index} at {pos}");
            }
            if left.len() > 2 && !short {
                let bytes = input("grid_wide_alpha", index + 2);
                let image = GridReader::parse(&bytes).unwrap().decode().unwrap();
                assert!(matches!(image.to_rgba8(), Err(Error::Unsupported(_))));
            }
        }
    }
}

#[test]
#[ignore = "libheif 1.23.7 in-memory fixtures"]
fn upstream_unc_mixed_samples() {
    for case in 0..36 {
        let bytes = input("mixed_interleave_bit_depth", case);
        let image = Image::decode(&bytes).unwrap_or_else(|e| panic!("case {case}: {e}"));
        assert_eq!(image.planes.len(), 3);
        for (i, c) in image.layout.components.iter().enumerate() {
            let max = (1u32 << c.depth) - 1;
            let (w, h) = image
                .layout
                .dimensions(i, image.width, image.height)
                .unwrap();
            let plane = &image.planes[i];
            assert_eq!(plane.len(), (w * h) as usize * c.bytes());
            for (j, b) in plane.chunks_exact(c.bytes()).enumerate() {
                let (x, y) = (j as u32 % w, j as u32 / w);
                let v = (x * 37 + y * 101 + u32::from(c.kind) * 211).wrapping_mul(2654435761);
                let expected = if (x + y) % 3 == 0 {
                    max
                } else {
                    (v >> 7) & max
                };
                assert_eq!(
                    b,
                    &expected.to_le_bytes()[..c.bytes()],
                    "case {case}, component {i}, {x} {y}"
                );
            }
        }
    }
}

#[test]
#[ignore = "libheif 1.23.7 in-memory fixtures"]
fn upstream_unc_chroma_depth() {
    let image = Image::decode(&input("mixed_chroma_depth_overflow", 0)).unwrap();
    assert_eq!((image.width, image.height), (8, 8));
    for (i, (depth, kind, w)) in [(8, kind::Y, 8), (16, kind::CB, 4), (8, kind::CR, 4)]
        .into_iter()
        .enumerate()
    {
        let c = &image.layout.components[i];
        assert_eq!((c.depth, c.kind), (depth, kind));
        assert_eq!(image.layout.dimensions(i, 8, 8).unwrap(), (w, w));
        for (j, p) in image.planes[i].chunks_exact(c.bytes()).enumerate() {
            let value = [0, 0x1000, 0x40][i] + j as u16;
            assert_eq!(p, &value.to_le_bytes()[..c.bytes()]);
        }
    }
}

#[test]
#[ignore = "libheif 1.23.7 in-memory fixtures"]
fn upstream_unc_mixed_rgb_depth() {
    for bits in [[8, 8, 12], [12, 8, 8], [8, 12, 8]] {
        let bytes = fixture(&format!("mixed_rgb_{}_{}_{}", bits[0], bits[1], bits[2]));
        let image = Image::decode(&bytes).unwrap();
        let rgb = image.to_rgb8_interleaved().unwrap();
        assert_eq!(
            (image.width, image.height, rgb.len()),
            (64, 64, 64 * 64 * 3)
        );
        let result = image.to_sdr8().unwrap();
        for (i, v) in [100, 50, 25].into_iter().enumerate() {
            assert_eq!(image.layout.components[i].depth, bits[i]);
            assert_eq!(result.layout.components[i].depth, 8);
            assert_eq!(result.planes[i], [v; 64 * 64]);
            assert!(rgb.chunks_exact(3).all(|p| p[i] == v));
        }
    }
}

#[test]
#[ignore = "libheif 1.23.7 in-memory fixtures"]
fn upstream_unc_mixed_yuv_conversion() {
    let image = Image::decode(&input("mixed_chroma_depth_colorconv", 0)).unwrap();
    assert_eq!((image.width, image.height), (512, 512));
    assert!(matches!(image.to_rgb16_le(), Err(Error::Unsupported(_))));
    assert_eq!(image.to_rgb8_interleaved().unwrap().len(), 512 * 512 * 3);
    let sdr = image.to_sdr8().unwrap();
    for (i, v) in [0x10, 0x40, 0x80].into_iter().enumerate() {
        assert_eq!(sdr.layout.components[i].depth, 8);
        assert_eq!(sdr.planes[i][0], v);
    }
    let mono = Image::decode(&input("wide_component_colorconv", 0)).unwrap();
    assert_eq!((mono.width, mono.height), (4, 4));
    assert_eq!(mono.layout.components[0].depth, 64);
    assert!(matches!(
        mono.to_rgb8_interleaved(),
        Err(Error::Unsupported(_))
    ));
    assert!(matches!(mono.mono_to_yuv420(), Err(Error::Unsupported(_))));
    assert!(mono.to_sdr8().is_err());
}

fn compare(rgb: Vec<u8>, name: &str, depth: u16) {
    let expected = raw(&format!("{name}.rgb{depth}"));
    assert_eq!(rgb.len(), expected.len());
    assert_eq!(
        rgb.iter().zip(&expected).position(|(a, b)| a != b),
        None,
        "{name} RGB{depth}"
    );
}

#[test]
#[ignore = "libheif 1.23.7 Bayer fixtures"]
fn upstream_unc_bayer_depth() {
    for (source, target) in [(8, 8), (8, 10), (12, 8), (12, 12)] {
        let name = format!("bayer_{source}bit");
        let image = Image::decode(&fixture(&name)).unwrap();
        assert_eq!((image.width, image.height), (64, 64));
        assert_eq!(image.layout.components[0].depth, source);
        compare(image.demosaic_rgb(target).unwrap(), &name, target);
        let sdr = image.to_sdr8().unwrap();
        assert_eq!(sdr.layout.components[0].kind, kind::FILTER_ARRAY);
        assert_eq!(sdr.layout.pattern, image.layout.pattern);
    }
}

#[test]
#[ignore = "libheif 1.23.7 in-memory fixtures"]
fn upstream_unc_alpha_composite_depth() {
    let name = "alpha_composite_depth_mismatch/000";
    let image = Image::decode(&fixture(name)).unwrap();
    assert_eq!(
        image
            .layout
            .components
            .iter()
            .map(|c| c.depth)
            .collect::<Vec<_>>(),
        [16, 16, 8, 16]
    );
    assert!(matches!(
        image.composite_rgb16([u16::MAX; 3]),
        Err(Error::Unsupported(_))
    ));
    compare(image.composite_rgb8([255; 3]).unwrap(), name, 8);
}
