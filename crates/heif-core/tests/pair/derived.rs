// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{picture, single};
use heif_core::{
    Boxes, DerivedImage, DerivedItem,
    DerivedItem::{Coded, Grid, Identity},
    FileType,
    GridTransform::{Crop, Mirror, Rotate},
    ImageIndex, ItemError, Orientation, PrimaryItem, mux_derived,
};

fn grid(size: (u32, u32), inputs: &[u32]) -> DerivedItem<'_> {
    Grid {
        size,
        inputs,
        transforms: &[],
    }
}

fn identity(input: u32) -> DerivedItem<'static> {
    Identity {
        input,
        transforms: &[],
    }
}

#[test]
fn nested_graph_places_displayed_inputs_and_stores_shared_packets_once() {
    for av1 in [false, true] {
        for chroma in 0..=3 {
            for depth in [8, 10, 12] {
                let tile = picture(av1, chroma, 64, 96, depth, true);
                let src = PrimaryItem::parse(&tile).unwrap();
                let file = mux_derived(&[
                    Grid {
                        size: (128, 128),
                        inputs: &[3, 3],
                        transforms: &[
                            Rotate(1),
                            Crop {
                                left: 2,
                                top: 6,
                                width: 120,
                                height: 100,
                            },
                            Mirror(1),
                        ],
                    },
                    Coded(&tile),
                    Identity {
                        input: 4,
                        transforms: &[Rotate(1)],
                    },
                    Grid {
                        size: (128, 96),
                        inputs: &[2, 2],
                        transforms: &[Crop {
                            left: 0,
                            top: 8,
                            width: 128,
                            height: 64,
                        }],
                    },
                ])
                .unwrap();
                let index = ImageIndex::parse(&file).unwrap();
                assert!(index.top_level_images().map(|i| i.id).eq([1]));
                assert!(
                    FileType::parse(&file)
                        .unwrap()
                        .compatible_brands()
                        .all(|b| b != *b"miaf")
                );
                let graph = DerivedImage::parse(&file).unwrap();
                assert_eq!(graph.nodes().len(), 4);
                let root = graph.root();
                assert_eq!(root.display_size, (120, 100));
                assert_eq!(root.crop_index, 1);
                assert_eq!(
                    root.orientation,
                    [Orientation::Rotate(1), Orientation::Mirror(1)]
                );
                assert_eq!((root.columns, root.rows), (2, 1));
                assert_eq!(root.inputs, [3, 3]);
                let iden = graph.node(3).unwrap();
                assert!(iden.item.data.is_empty());
                assert_eq!((iden.item.width, iden.item.height), (128, 64));
                assert_eq!(iden.display_size, (64, 128));
                assert_eq!(graph.node(4).unwrap().inputs, [2, 2]);
                let leaf = &graph.node(2).unwrap().item;
                assert_eq!(leaf.data, src.data);
                assert_eq!(leaf.color, src.color);
                assert_eq!(leaf.hevc_config, src.hevc_config);
                assert_eq!(leaf.av1_config, src.av1_config);
                assert_eq!(leaf.pixel_depths, src.pixel_depths);
                let data = Boxes::new(&file).last().unwrap().unwrap().payload;
                assert_eq!(data.len(), 2 * 8 + src.data.len());
            }
        }
    }
}

#[test]
fn identity_retains_coded_clean_aperture_and_never_exposes_padding() {
    let tile = single(false, 1, 65, 67);
    let source = PrimaryItem::parse(&tile).unwrap();
    let file = mux_derived(&[identity(2), Coded(&tile)]).unwrap();
    let graph = DerivedImage::parse(&file).unwrap();
    assert_eq!(graph.root().display_size, (65, 67));
    assert_eq!(graph.root().item.color, source.color);
    assert_eq!(graph.node(2).unwrap().item.color, source.color);
    assert_eq!(
        graph.node(2).unwrap().item.clean_aperture,
        source.clean_aperture
    );
    assert!(mux_derived(&[grid((66, 68), &[2]), Coded(&tile)]).is_err());
    assert!(mux_derived(&[grid((130, 67), &[2, 2]), Coded(&tile)]).is_err());
}

#[test]
fn writer_rejects_inconsistent_sources_roles_and_geometry() {
    let tile = picture(true, 1, 64, 64, 10, true);
    let leaf = Coded(&tile);
    for other in [
        picture(false, 1, 64, 64, 10, true),
        picture(true, 1, 64, 64, 8, true),
        picture(true, 2, 64, 64, 10, true),
        picture(true, 1, 64, 66, 10, true),
    ] {
        assert!(mux_derived(&[grid((128, 64), &[2, 3]), leaf, Coded(&other)]).is_err());
    }
    assert!(mux_derived(&[]).is_err());
    assert!(mux_derived(&[leaf]).is_err());
    assert!(mux_derived(&[identity(2), leaf, leaf]).is_err());
    let mask = picture(true, 0, 64, 64, 8, true);
    let alpha = heif_core::mux_alpha(&tile, &mask, false).unwrap();
    assert!(mux_derived(&[identity(2), Coded(&alpha)]).is_err());
    let mut extra = tile.clone();
    extra.extend_from_slice(b"\0\0\0\x08free");
    assert!(mux_derived(&[identity(2), Coded(&extra)]).is_err());
    for id in [0, 1, 4, u32::MAX] {
        assert!(mux_derived(&[identity(2), identity(id), leaf]).is_err());
    }
    assert!(mux_derived(&[grid((64, 64), &[]), leaf]).is_err());
    assert!(mux_derived(&[grid((65, 64), &[2, 2]), leaf]).is_err());
    let small = single(true, 1, 62, 64);
    assert!(mux_derived(&[grid((124, 64), &[2, 2]), Coded(&small)]).is_err());
    let bad = Identity {
        input: 2,
        transforms: &[Rotate(1), Rotate(1)],
    };
    assert!(mux_derived(&[bad, leaf]).is_err());
}

#[test]
fn writer_accounts_for_expanded_work_and_longest_paths() {
    let tile = single(true, 1, 64, 64);
    let leaf = Coded(&tile);
    let file = mux_derived(&[grid((27 * 64, 37 * 64), &[2; 999]), leaf]).unwrap();
    assert_eq!(DerivedImage::parse(&file).unwrap().root().inputs.len(), 999);
    assert_eq!(
        mux_derived(&[grid((40 * 64, 25 * 64), &[2; 1000]), leaf]),
        Err(ItemError::Limit)
    );
    // The descriptor pushes expanded data over 256 MiB even though the
    // shared packet would occupy just 1 MiB in the output.
    let large_packet = heif_core::SingleImage::Avif {
        config: [0x81, 0, 0x0c, 0],
        packet: &vec![0; 1 << 20],
    }
    .mux(64, 64)
    .unwrap();
    assert_eq!(
        mux_derived(&[grid((1024, 1024), &[2; 256]), Coded(&large_packet)]),
        Err(ItemError::Limit)
    );

    let mut chain: Vec<_> = (2..=33)
        .map(|input| Identity {
            input,
            transforms: &[Rotate(1)],
        })
        .collect();
    chain.push(leaf);
    DerivedImage::parse(&mux_derived(&chain).unwrap()).unwrap();
    chain[0] = Identity {
        input: 2,
        transforms: &[Rotate(1), Mirror(0)],
    };
    assert_eq!(mux_derived(&chain), Err(ItemError::Limit));
    let mut deep: Vec<_> = (2..=34).map(identity).collect();
    deep.push(leaf);
    assert_eq!(mux_derived(&deep), Err(ItemError::Limit));

    let big = picture(false, 1, 12000, 11000, 10, true);
    let crop = Identity {
        input: 3,
        transforms: &[Crop {
            left: 0,
            top: 0,
            width: 64,
            height: 64,
        }],
    };
    assert_eq!(
        mux_derived(&[grid((192, 64), &[2, 2, 2]), crop, Coded(&big)]),
        Err(ItemError::Limit)
    );
}
