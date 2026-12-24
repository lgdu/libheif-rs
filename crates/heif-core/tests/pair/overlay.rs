// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{picture, single};
use heif_core::{
    Boxes, FileType, GridTransform, ImageIndex, ItemError, Orientation, OverlayImage, OverlayInput,
    OverlayLayer, PrimaryItem, mux_overlay,
};

const BG: [u16; 4] = [0x1234, 0x5678, 0x9abc, 0xdef0];

fn input(color: &[u8]) -> OverlayInput<'_> {
    OverlayInput {
        color,
        alpha: None,
        premultiplied: false,
    }
}

fn layer(id: u32, x: i32, y: i32) -> OverlayLayer {
    OverlayLayer { id, x, y }
}

#[test]
fn signed_offsets_use_the_shortest_shared_field_width() {
    let tile = single(true, 1, 64, 64);
    for (width, x, y, flag) in [
        (65535, -32768, 32767, 0),
        (65536, -32768, 32767, 1),
        (240, -32769, 0, 1),
        (240, 0, 32768, 1),
        (240, i32::MIN, i32::MAX, 1),
    ] {
        let layers = [layer(2, x, y), layer(2, -2, 20)];
        let file = mux_overlay((width, 20), BG, &[input(&tile)], &layers, &[]).unwrap();
        let canvas = OverlayImage::parse(&file).unwrap();
        assert_eq!(canvas.layers, layers);
        assert_eq!(canvas.background, BG);
        assert_eq!(canvas.display_size, (width, 20));
        let mut expected = vec![0, flag, 0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc, 0xde, 0xf0];
        for word in [width, 20, x as u32, y as u32, (-2i32) as u32, 20] {
            match flag {
                0 => expected.extend((word as u16).to_be_bytes()),
                _ => expected.extend(word.to_be_bytes()),
            }
        }
        assert_eq!(canvas.item.data.as_ref(), expected);
        // Both references share a single copy of the source payload.
        let mdat = Boxes::new(&file).last().unwrap().unwrap();
        assert_eq!(mdat.kind, *b"mdat");
        assert_eq!(
            mdat.payload.len(),
            expected.len() + PrimaryItem::parse(&tile).unwrap().data.len()
        );
    }
}

#[test]
fn layers_preserve_order_apertures_alpha_and_compressed_samples() {
    for av1 in [true, false] {
        for chroma in 0..=3 {
            for depth in [8, 10, 12] {
                let a = picture(av1, chroma, 65, 67, depth, true);
                let b = single(av1, 1, 64, 64);
                let c = single(av1, 3, 69, 71);
                let mask_a = picture(av1, 0, 65, 67, 12, true);
                let mask_c = picture(av1, 0, 69, 71, 8, true);
                let layers = [
                    layer(3, -10, -10),
                    layer(2, 1, 2),
                    layer(4, 11, 8),
                    layer(2, 23, 12),
                    layer(3, -1, 70),
                ];
                let file = mux_overlay(
                    (104, 90),
                    BG,
                    &[
                        input(&b),
                        OverlayInput {
                            color: &a,
                            alpha: Some(&mask_a),
                            premultiplied: true,
                        },
                        OverlayInput {
                            color: &c,
                            alpha: Some(&mask_c),
                            premultiplied: false,
                        },
                    ],
                    &layers,
                    &[
                        GridTransform::Rotate(1),
                        GridTransform::Crop {
                            left: 4,
                            top: 2,
                            width: 80,
                            height: 100,
                        },
                        GridTransform::Mirror(0),
                    ],
                )
                .unwrap();
                let index = ImageIndex::parse(&file).unwrap();
                assert!(index.top_level_images().map(|info| info.id).eq([1]));
                assert!(
                    index
                        .items()
                        .iter()
                        .filter(|info| info.id != 1)
                        .all(|i| i.hidden)
                );
                assert!(
                    FileType::parse(&file)
                        .unwrap()
                        .compatible_brands()
                        .all(|b| b != *b"miaf")
                );
                let canvas = index.overlay_image(1).unwrap();
                assert_eq!(canvas.layers, layers);
                assert_eq!(canvas.crop_index, 1);
                assert_eq!(
                    canvas.orientation,
                    [Orientation::Rotate(1), Orientation::Mirror(0)]
                );
                assert_eq!(canvas.display_size, (80, 100));
                assert_eq!(canvas.item.pixel_depths.unwrap(), [depth; 3]);
                assert_eq!(canvas.alpha_id(2), None);
                assert_eq!(canvas.alpha_id(3), Some(5));
                assert_eq!(canvas.alpha_id(4), Some(6));
                assert!(canvas.premultiplied(3));
                assert!(!canvas.premultiplied(4));
                for (id, src) in (2u32..).zip([&b, &a, &c, &mask_a, &mask_c]) {
                    let node = canvas.node(id).unwrap();
                    let parsed = PrimaryItem::parse(src).unwrap();
                    assert_eq!(node.item.data, parsed.data);
                    assert_eq!(node.item.hevc_config, parsed.hevc_config);
                    assert_eq!(node.item.av1_config, parsed.av1_config);
                    assert_eq!(node.item.pixel_depths, parsed.pixel_depths);
                    assert_eq!(node.item.clean_aperture, parsed.clean_aperture);
                    if id < 5 {
                        assert_eq!(node.item.color, parsed.color);
                    }
                }
            }
        }
    }
}

#[test]
fn writer_rejects_unsupported_sources_and_geometry() {
    let low = single(true, 1, 64, 64);
    let high = picture(true, 1, 64, 64, 10, true);
    let other = single(false, 1, 64, 64);
    let src = input(&low);
    let one = [layer(2, 0, 0)];
    let encode = |inputs: &[OverlayInput<'_>], placements: &[OverlayLayer]| {
        mux_overlay((64, 64), BG, inputs, placements, &[])
    };
    for id in [0, 1, 3, u32::MAX] {
        assert!(encode(&[src], &[layer(id, 0, 0)]).is_err());
    }
    assert!(encode(&[], &[]).is_err());
    assert!(encode(&[src], &[]).is_err());
    assert!(encode(&[src, src], &one).is_err());
    assert_eq!(encode(&[src], &[one[0]; 6]), Err(ItemError::Limit));
    for second in [&high, &other] {
        // Reject higher-depth colors even if clipped off the right edge.
        assert!(encode(&[src, input(second)], &[one[0], layer(3, 64, 0)]).is_err());
    }
    assert!(
        encode(
            &[OverlayInput {
                premultiplied: true,
                ..src
            }],
            &one
        )
        .is_err()
    );
    for mask in [
        single(true, 1, 64, 64),
        single(false, 0, 64, 64),
        single(true, 0, 64, 62),
    ] {
        assert!(
            encode(
                &[OverlayInput {
                    alpha: Some(&mask),
                    ..src
                }],
                &one
            )
            .is_err()
        );
    }
    let mut extra = low.clone();
    extra.extend_from_slice(b"\0\0\0\x08free");
    assert!(encode(&[input(&extra)], &one).is_err());
    let alpha = heif_core::mux_alpha(&low, &single(true, 0, 64, 64), false).unwrap();
    assert!(encode(&[input(&alpha)], &one).is_err());
    for size in [(0, 1), (1, 0), (u32::MAX, 1), (12000, 12000)] {
        assert!(mux_overlay(size, BG, &[src], &one, &[]).is_err());
    }
    assert!(mux_overlay((64, 64), BG, &[src], &one, &[GridTransform::Mirror(2)]).is_err());
}

#[test]
fn repeated_and_invisible_layers_still_count_towards_pixel_limits() {
    let color = single(true, 1, 11900, 11900);
    let mask = single(true, 0, 11900, 11900);
    let src = OverlayInput {
        color: &color,
        alpha: Some(&mask),
        premultiplied: false,
    };
    let encode = |size, layers: &[OverlayLayer]| mux_overlay(size, BG, &[src], layers, &[]);
    let outside = layer(2, i32::MIN, 0);
    assert!(encode((16, 16), &[outside; 2]).is_ok());
    assert_eq!(encode((16, 16), &[outside; 3]), Err(ItemError::Limit));
    assert_eq!(encode((2048, 2048), &[outside; 2]), Err(ItemError::Limit));
}
