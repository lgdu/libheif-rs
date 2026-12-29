// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;
use heif_core::{
    DerivedItem::{Coded, Grid, Identity},
    GridTransform::{Crop, Mirror, Rotate},
    mux_derived,
};

fn coded(offset: u8) -> Vec<u8> {
    let input = (0..64 * 64 * 3)
        .map(|i| ((i / 19) as u8).wrapping_add(offset))
        .collect::<Vec<_>>();
    crate::encode_lossless(&input, 64, 64).unwrap()
}

#[test]
fn root_and_nested_transforms_are_local() {
    let src = coded(13);
    let file = mux_derived(&[
        Grid {
            size: (126, 122),
            inputs: &[2, 2],
            transforms: &[
                Rotate(1),
                Crop {
                    left: 4,
                    top: 6,
                    width: 112,
                    height: 100,
                },
            ],
        },
        Identity {
            input: 3,
            transforms: &[Mirror(1)],
        },
        Grid {
            size: (128, 64),
            inputs: &[4, 4],
            transforms: &[],
        },
        Coded(&src),
    ])
    .unwrap();
    let d = DerivedDecoder::new(&file, true).unwrap();
    assert_eq!(d.image().nodes().len(), 4);
    assert_eq!(
        DerivedDecoder::for_item(&file, 1, true).unwrap().tiling(),
        d.tiling()
    );
    assert!(DerivedDecoder::for_item(&file, 2, true).is_err());
    assert_eq!(d.tiling().visible_size(), (112, 100));
    assert_eq!(d.tile_id(1, 0).unwrap(), 2);
    assert_eq!(d.item_tile_id(3, 1, 0).unwrap(), 4);
    assert_eq!(d.item_tiling(2).unwrap().visible_size(), (128, 64));
    assert!(d.item_tile_id(2, 0, 0).is_err());
    assert!(d.item_tiling(0).is_err());
    assert!(d.decode_tile_planar(0, 1).is_err());
    assert!(d.decode_item_planar(u32::MAX).is_err());
    assert!(d.decode_planar_with_threads(0).is_err());
    assert!(d.decode_planar_with_threads(65).is_err());
    let full = d.decode_planar().unwrap();
    let rgb = d.decode_rgb().unwrap();
    assert_eq!(crate::decode(&file).unwrap().rgb, rgb.rgb);
    assert_eq!(crate::decode_item(&file, 1).unwrap().rgb, rgb.rgb);
    assert_eq!(
        crate::decode_item_planar(&file, 1).unwrap().bytes,
        full.bytes
    );
    assert_eq!(
        crate::decode_planar_with_threads(&file, 4).unwrap().bytes,
        full.bytes
    );
    let mut dst = vec![0xcc; full.bytes.len() + 1];
    crate::decode_planar_into(&file, &mut dst).unwrap();
    assert_eq!(dst.pop(), Some(0xcc));
    assert_eq!(dst, full.bytes);
    let wide = d.decode_wide(WideFormat::RgbLe).unwrap();
    assert_eq!(
        crate::decode_wide(&file, WideFormat::RgbLe).unwrap().bytes,
        wide.bytes
    );
    let rgba = crate::decode_rgba(&file).unwrap();
    for (color, with_alpha) in rgb.rgb.chunks_exact(3).zip(rgba.rgba.chunks_exact(4)) {
        assert_eq!(&with_alpha[..3], color);
        assert_eq!(with_alpha[3], 255);
    }
    let (wide_alpha, prem) = crate::decode_wide_rgba(&file, WideFormat::RgbaLe).unwrap();
    assert!(!prem);
    assert_eq!(wide_alpha.bytes.len(), 112 * 100 * 8);
    let raw = DerivedDecoder::new(&file, false).unwrap();
    assert_eq!(raw.tiling().visible_size(), (126, 122));
    assert_eq!(raw.decode_planar().unwrap().width, 126);
    assert_eq!(
        raw.decode_item_planar(2).unwrap().bytes,
        raw.decode_item_planar(3).unwrap().bytes
    );
    for x in 0..2 {
        let (left, top, w, h) = d.tiling().visible_rect(x, 0).unwrap();
        let tile = d.decode_visible_tile_planar(x, 0).unwrap();
        assert_eq!(
            tile.bytes,
            full.crop(left, 112 - left - w, top, 100 - top - h)
                .unwrap()
                .bytes
        );
    }
}

#[test]
fn identity_exposes_one_tile_and_preserves_precision() {
    let src = coded(0);
    let file = mux_derived(&[
        Identity {
            input: 2,
            transforms: &[
                Crop {
                    left: 4,
                    top: 2,
                    width: 48,
                    height: 60,
                },
                Rotate(3),
            ],
        },
        Coded(&src),
    ])
    .unwrap();
    let d = DerivedDecoder::new(&file, true).unwrap();
    assert!(d.tile_id(0, 0).is_err());
    assert_eq!(d.tiling().visible_size(), (60, 48));
    assert_eq!(d.decode_tile_planar(0, 0).unwrap().width, 64);
    let visible = d.decode_visible_tile_planar(0, 0).unwrap();
    assert_eq!(crate::decode_planar(&file).unwrap().bytes, visible.bytes);
    assert_eq!(
        crate::decode(&file).unwrap().rgb,
        d.decode_rgb().unwrap().rgb
    );
    assert_eq!(
        d.decode_item_planar(2).unwrap().bytes,
        crate::decode_planar(&src).unwrap().bytes
    );
}

#[test]
fn reading_one_branch_does_not_submit_a_broken_sibling() {
    let a = coded(8);
    let b = coded(119);
    let mut file = mux_derived(&[
        Grid {
            size: (128, 128),
            inputs: &[2, 3],
            transforms: &[Rotate(1)],
        },
        Grid {
            size: (64, 128),
            inputs: &[4, 4],
            transforms: &[],
        },
        Grid {
            size: (64, 128),
            inputs: &[4, 5],
            transforms: &[],
        },
        Coded(&a),
        Coded(&b),
    ])
    .unwrap();
    let packet = heif_core::PrimaryItem::parse(&b).unwrap().data;
    let start = file
        .windows(packet.len())
        .position(|candidate| candidate == &*packet)
        .unwrap();
    file[start..start + packet.len()].fill(0);
    let d = DerivedDecoder::new(&file, true).unwrap();
    assert_eq!(d.tile_id(0, 1).unwrap(), 2);
    assert!(d.decode_tile_planar(0, 1).is_ok());
    assert_eq!(
        d.decode_item_tile_planar(3, 0, 0).unwrap().bytes,
        crate::decode_planar(&a).unwrap().bytes
    );
    assert!(d.decode_item_tile_planar(3, 0, 1).is_err());
    assert!(d.decode_planar_with_threads(4).is_err());
}

#[test]
fn deepest_supported_grid_chain_decodes_as_one_visible_picture() {
    let file = coded(7);
    let links: Vec<_> = (2..=33).map(|id| [id]).collect();
    let mut items: Vec<_> = links
        .iter()
        .map(|inputs| Grid {
            size: (64, 64),
            inputs,
            transforms: &[],
        })
        .collect();
    items.push(Coded(&file));
    let graph = mux_derived(&items).unwrap();
    let expected = crate::decode_planar(&file).unwrap();
    assert_eq!(
        crate::decode_planar_with_threads(&graph, 4).unwrap().bytes,
        expected.bytes
    );
}

#[test]
fn p192_odd_aperture_interpolates_422_across_child_boundaries() {
    use crate::{EncodeMode, Format, encode_planar};
    for format in [Format::I422, Format::I422p10, Format::I422p12] {
        let bits = format.bit_depth();
        let step = format.bytes_per_sample();
        let sample = |p: u32, x: u32, y: u32| (p * 373 + x * 105 + y * 67) % (1 << bits);
        let mut bytes = Vec::new();
        for plane in 0..3 {
            for y in 0..64 {
                for x in 0..if plane == 0 { 64 } else { 32 } {
                    bytes.extend_from_slice(&sample(plane, x, y).to_le_bytes()[..step]);
                }
            }
        }
        let tile = encode_planar(
            &PlanarImage {
                width: 64,
                height: 64,
                format,
                source_color: heif_pixels::ENCODE_COLOR,
                bytes,
            },
            EncodeMode::Lossless,
        )
        .unwrap();
        let crop = [Crop {
            left: 3,
            top: 5,
            width: 121,
            height: 119,
        }];
        let direct = heif_core::mux_grid_with_transforms(
            &[&tile, &tile, &tile, &tile],
            heif_core::GridView {
                size: (128, 128),
                canvas: &crop,
                tiles: &[&[Rotate(2)], &[], &[], &[Rotate(2)]],
            },
            None,
        )
        .unwrap();
        let file = mux_derived(&[
            Grid {
                size: (128, 128),
                inputs: &[2, 3, 3, 2],
                transforms: &crop,
            },
            Identity {
                input: 3,
                transforms: &[Rotate(2)],
            },
            Coded(&tile),
        ])
        .unwrap();
        // Map each centre and its neighbour independently. At 63/64 they
        // belong to different oriented children, never to replicated edges.
        let mut expected = Vec::new();
        for plane in 0..3 {
            let width = if plane == 0 { 64 } else { 32 };
            let fetch = |x: u32, y: u32| {
                let flip = x / width == y / 64;
                let (x, y) = (x % width, y % 64);
                if flip {
                    sample(plane, width - 1 - x, 63 - y)
                } else {
                    sample(plane, x, y)
                }
            };
            for y in 5..124 {
                for x in 3..124 {
                    let v = if plane == 0 {
                        fetch(x, y)
                    } else {
                        let adjacent = if x % 2 == 0 { x / 2 - 1 } else { x / 2 + 1 };
                        (3 * fetch(x / 2, y) + fetch(adjacent, y) + 2) / 4
                    };
                    expected.extend_from_slice(&v.to_le_bytes()[..step]);
                }
            }
        }
        let decoder = DerivedDecoder::new(&file, true).unwrap();
        for threads in [1, 4] {
            let actual = decoder.decode_planar_with_threads(threads).unwrap();
            let flat = crate::decode_planar_with_threads(&direct, threads).unwrap();
            assert!(flat.bytes == expected);
            assert_eq!((actual.width, actual.height), (121, 119));
            assert!(actual.bytes == expected);
        }
        if let Some(path) = std::env::var_os("HEIF_P19_GRID_OUTPUT") {
            let ext = if cfg!(heif_av1) { "avif" } else { "heic" };
            let name = std::path::Path::new(&path).join(format!("odd422-{bits}.{ext}"));
            std::fs::write(
                name.with_file_name(format!("direct422-{bits}.{ext}")),
                direct,
            )
            .unwrap();
            std::fs::write(&name, file).unwrap();
            std::fs::write(name.with_extension(format!("{ext}.yuv")), expected).unwrap();
        }
    }
}
