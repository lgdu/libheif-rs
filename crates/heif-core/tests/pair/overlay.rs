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

#[test]
fn nested_graph_can_place_the_same_child_and_leaf_at_multiple_levels() {
    use heif_core::{
        OverlayItem::{Canvas, Coded},
        mux_overlay_graph,
    };
    for av1 in [true, false] {
        let base = picture(av1, 1, 64, 64, 10, true);
        let small = single(av1, 3, 64, 64);
        let mask = picture(av1, 0, 64, 64, 12, true);
        let file = mux_overlay_graph(&[
            Canvas {
                size: (128, 90),
                background: BG,
                layers: &[
                    layer(3, 0, 0),
                    layer(2, -7, 3),
                    layer(2, 41, 12),
                    layer(4, 10, -25),
                ],
                transforms: &[GridTransform::Mirror(0)],
            },
            Canvas {
                size: (90, 68),
                background: [0; 4],
                layers: &[layer(4, i32::MIN, i32::MAX), layer(4, -8, 5)],
                transforms: &[GridTransform::Rotate(1)],
            },
            Coded(input(&base)),
            Coded(OverlayInput {
                color: &small,
                alpha: Some(&mask),
                premultiplied: true,
            }),
        ])
        .unwrap();
        let index = ImageIndex::parse(&file).unwrap();
        assert_eq!(index.items().len(), 5);
        let graph = index.overlay_image(1).unwrap();
        let child = graph.nested(2).unwrap();
        assert_eq!(graph.item.pixel_depths.unwrap(), [10; 3]);
        assert_eq!(child.item.pixel_depths.unwrap(), [8; 3]);
        assert_eq!(graph.item.data[1], 0);
        assert_eq!(child.item.data[1], 1);
        assert_eq!(child.display_size, (68, 90));
        for image in [&graph, child] {
            assert_eq!(image.alpha_id(4), Some(5));
            assert!(image.premultiplied(4));
            assert_eq!(
                image.node(5).unwrap().item.data,
                PrimaryItem::parse(&mask).unwrap().data
            );
        }
        let packets = [&base, &small, &mask]
            .into_iter()
            .map(|i| PrimaryItem::parse(i).unwrap().data.len())
            .sum::<usize>();
        assert_eq!(
            Boxes::new(&file).last().unwrap().unwrap().payload.len(),
            graph.item.data.len() + child.item.data.len() + packets
        );
    }
}

#[test]
fn graph_rejects_cycles_depth_overflow_unused_and_incompatible_inputs() {
    use heif_core::{
        OverlayItem,
        OverlayItem::{Canvas, Coded},
        mux_overlay_graph,
    };
    fn canvas(layers: &[OverlayLayer]) -> OverlayItem<'_> {
        Canvas {
            size: (8, 8),
            background: BG,
            layers,
            transforms: &[],
        }
    }
    let low = single(true, 3, 64, 64);
    let high = picture(true, 3, 64, 64, 12, true);
    let src = Coded(input(&low));
    let one = [layer(1, 0, 0)];
    let two = [layer(2, 0, 0)];
    let three = [layer(3, 0, 0)];
    let four = [layer(4, 0, 0)];
    let five = [layer(5, 0, 0)];
    assert!(mux_overlay_graph(&[]).is_err());
    assert!(mux_overlay_graph(&[src]).is_err());
    assert!(mux_overlay_graph(&[canvas(&one)]).is_err());
    assert!(mux_overlay_graph(&[canvas(&two), canvas(&one)]).is_err());
    assert!(mux_overlay_graph(&[canvas(&two), src, src]).is_err());
    assert!(mux_overlay_graph(&[canvas(&two), canvas(&three), src]).is_ok());
    assert_eq!(
        mux_overlay_graph(&[
            canvas(&two),
            canvas(&three),
            canvas(&four),
            canvas(&five),
            src
        ]),
        Err(ItemError::Limit)
    );
    assert!(
        mux_overlay_graph(&[
            canvas(&[two[0], three[0]]),
            src,
            canvas(&four),
            Coded(input(&high))
        ])
        .is_err()
    );
    // The 8x8 visible area leaves almost all of the colour clipped.
    // Each of the six uses is still charged against the pre-crop budget.
    let huge = single(true, 1, 11900, 11900);
    assert_eq!(
        mux_overlay_graph(&[
            canvas(&[two[0]; 2]),
            canvas(&[three[0]; 3]),
            Coded(input(&huge))
        ]),
        Err(ItemError::Limit)
    );
}

#[test]
fn shared_opaque_graphs_remap_local_ids_and_keep_source_profiles() {
    use heif_core::{
        DerivedItem::{Coded, Grid, Identity},
        OverlayItem::{Canvas, Coded as Direct, Derived},
        mux_overlay_graph,
    };
    for av1 in [false, true] {
        let srgb = picture(av1, 1, 64, 64, 10, true);
        let mut p3 = srgb.clone();
        let primary = super::offset(&p3, b"nclx") + 1;
        p3[primary] = 12;
        let mask = single(av1, 0, 64, 64);
        let file = mux_overlay_graph(&[
            Canvas {
                size: (90, 72),
                background: BG,
                layers: &[layer(3, -7, 0), layer(2, 3, 4), layer(5, 22, 30)],
                transforms: &[],
            },
            Canvas {
                size: (96, 86),
                background: BG,
                layers: &[layer(4, 1, 2), layer(3, 30, 11), layer(4, 37, 50)],
                transforms: &[GridTransform::Mirror(0)],
            },
            Derived(&[
                Grid {
                    size: (126, 96),
                    inputs: &[2, 3, 2, 3],
                    transforms: &[GridTransform::Rotate(1)],
                },
                Identity {
                    input: 3,
                    transforms: &[GridTransform::Rotate(2)],
                },
                Coded(&srgb),
            ]),
            Derived(&[
                Identity {
                    input: 2,
                    transforms: &[GridTransform::Mirror(1)],
                },
                Coded(&p3),
            ]),
            Direct(OverlayInput {
                color: &p3,
                alpha: Some(&mask),
                premultiplied: true,
            }),
        ])
        .unwrap();
        let index = ImageIndex::parse(&file).unwrap();
        assert_eq!(index.items().len(), 9);
        assert!(
            index
                .items()
                .iter()
                .all(|item| item.hidden == (item.id != 1))
        );
        let root = index.overlay_image(1).unwrap();
        let child = root.nested(2).unwrap();
        for canvas in [&root, child] {
            let graph = canvas.derived(3).unwrap();
            assert_eq!(graph.root().inputs, [6, 7, 6, 7]);
            assert_eq!(graph.root().display_size, (96, 126));
            assert_eq!(graph.node(6).unwrap().inputs, [7]);
            assert_eq!(
                graph.node(7).unwrap().item.data,
                PrimaryItem::parse(&srgb).unwrap().data
            );
            assert_eq!(graph.node(7).unwrap().item.color.unwrap().primaries, 1);
            assert_eq!(canvas.item.pixel_depths.unwrap(), [10; 3]);
        }
        assert_eq!(child.derived(4).unwrap().root().inputs, [8]);
        for node in [child.node(4), child.node(8), root.node(5)] {
            assert_eq!(node.unwrap().item.color.unwrap().primaries, 12);
        }
        assert_eq!(root.alpha_id(5), Some(9));
        assert!(root.premultiplied(5));
        assert_eq!(
            root.node(9).unwrap().item.data,
            PrimaryItem::parse(&mask).unwrap().data
        );
    }
}

#[test]
fn derived_layers_validate_local_topology_codec_depth_and_colour() {
    use heif_core::{
        DerivedItem::{Coded, Grid, Identity},
        OverlayItem::{Canvas, Coded as Direct, Derived},
        mux_overlay_graph,
    };
    let low = picture(true, 1, 64, 64, 8, true);
    let mut p3 = low.clone();
    let primary = super::offset(&p3, b"nclx") + 1;
    p3[primary] = 12;
    let other = single(false, 1, 64, 64);
    let high = picture(true, 1, 64, 64, 10, true);
    let encode = |graph: &[heif_core::DerivedItem<'_>]| {
        mux_overlay_graph(&[
            Canvas {
                size: (64, 64),
                background: BG,
                layers: &[layer(2, 0, 0), layer(3, 45, 0)],
                transforms: &[],
            },
            Direct(input(&low)),
            Derived(graph),
        ])
    };
    let id = Identity {
        input: 2,
        transforms: &[],
    };
    assert!(encode(&[id, Coded(&p3)]).is_ok());
    assert!(encode(&[]).is_err());
    assert!(encode(&[Coded(&low)]).is_err());
    assert!(encode(&[id, Coded(&low), Coded(&low)]).is_err());
    assert!(encode(&[id, Coded(&other)]).is_err());
    assert!(encode(&[id, Coded(&high)]).is_err());
    assert!(encode(&[id, id, Coded(&low)]).is_err());
    let grid = Grid {
        size: (128, 64),
        inputs: &[2, 3],
        transforms: &[],
    };
    assert!(encode(&[grid, Coded(&low), Coded(&p3)]).is_err());
}

#[test]
fn derived_layers_charge_their_full_paths_on_every_placement() {
    use heif_core::{
        DerivedItem::{Coded, Grid, Identity},
        GridTransform::{Mirror, Rotate},
        OverlayItem::{Canvas, Derived},
        mux_overlay_graph,
    };
    let tile = single(true, 1, 64, 64);
    let clipped = layer(2, i32::MAX, 0);
    let encode = |graph: &[heif_core::DerivedItem<'_>], n, ops: &[GridTransform]| {
        mux_overlay_graph(&[
            Canvas {
                size: (8, 8),
                background: BG,
                layers: &vec![clipped; n],
                transforms: ops,
            },
            Derived(graph),
        ])
    };
    // One canvas and three placements of 333 visits reach exactly 1000.
    let at_limit = [
        Grid {
            size: (83 * 64, 4 * 64),
            inputs: &[2; 332],
            transforms: &[],
        },
        Coded(&tile),
    ];
    OverlayImage::parse(&encode(&at_limit, 3, &[]).unwrap()).unwrap();
    assert_eq!(encode(&at_limit, 4, &[]), Err(ItemError::Limit));
    let mut chain: Vec<_> = (2..=32)
        .map(|input| Identity {
            input,
            transforms: &[Rotate(2)],
        })
        .collect();
    chain.push(Coded(&tile));
    OverlayImage::parse(&encode(&chain, 1, &[Mirror(1)]).unwrap()).unwrap();
    assert_eq!(
        encode(&chain, 1, &[Rotate(2), Mirror(0)]),
        Err(ItemError::Limit)
    );
    // Visit the graph at depth one before placing it on a longer path.
    let result = mux_overlay_graph(&[
        Canvas {
            size: (8, 8),
            background: BG,
            layers: &[clipped, layer(3, 0, 0)],
            transforms: &[],
        },
        Derived(&chain),
        Canvas {
            size: (8, 8),
            background: BG,
            layers: &[clipped],
            transforms: &[],
        },
    ]);
    assert_eq!(result, Err(ItemError::Limit));
    let big = single(true, 1, 11900, 11900);
    let huge = [
        Identity {
            input: 2,
            transforms: &[],
        },
        Coded(&big),
    ];
    assert!(encode(&huge, 2, &[]).is_ok());
    assert_eq!(encode(&huge, 3, &[]), Err(ItemError::Limit));
    let packet = heif_core::SingleImage::Avif {
        config: [0x81, 0, 0x0c, 0],
        packet: &vec![0; 1 << 20],
    }
    .mux(64, 64)
    .unwrap();
    let repeated = [
        Grid {
            size: (16 * 64, 8 * 64),
            inputs: &[2; 128],
            transforms: &[],
        },
        Coded(&packet),
    ];
    assert!(encode(&repeated, 1, &[]).is_ok());
    assert_eq!(encode(&repeated, 2, &[]), Err(ItemError::Limit));
}
