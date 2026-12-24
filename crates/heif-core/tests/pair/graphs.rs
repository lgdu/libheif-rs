// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{
    gain::{HDR, ONE, THREE},
    picture, single,
};
use heif_core::{
    DerivedItem::{self, Coded, Grid, Identity},
    GridTransform::{Crop, Mirror, Rotate},
    ImageIndex, ItemError, Orientation, PrimaryItem, mux_derived_with_graphs,
};

fn mask(file: &[u8]) -> [DerivedItem<'_>; 3] {
    [
        Identity {
            input: 2,
            transforms: &[
                Rotate(1),
                Crop {
                    left: 1,
                    top: 2,
                    width: 60,
                    height: 184,
                },
                Mirror(1),
            ],
        },
        Grid {
            size: (192, 64),
            inputs: &[3, 3],
            transforms: &[Mirror(0)],
        },
        Coded(file),
    ]
}

fn texture(file: &[u8]) -> [DerivedItem<'_>; 3] {
    [
        Grid {
            size: (96, 64),
            inputs: &[2],
            transforms: &[
                Rotate(3),
                Crop {
                    left: 1,
                    top: 2,
                    width: 30,
                    height: 92,
                },
                Mirror(0),
            ],
        },
        Identity {
            input: 3,
            transforms: &[Mirror(1)],
        },
        Coded(file),
    ]
}

#[test]
fn separate_display_graphs_preserve_ids_payloads_and_ordered_transforms() {
    for av1 in [false, true] {
        let base = single(av1, 1, 60, 184);
        for depth in [8, 10, 12] {
            let alpha = picture(av1, 0, 96, 64, depth, true);
            for (chroma, metadata) in [(0, &ONE), (3, &THREE)] {
                let gain = single(av1, chroma, 96, 64);
                for prem in [false, true] {
                    let file = mux_derived_with_graphs(
                        &[Coded(&base)],
                        Some((&mask(&alpha), prem)),
                        Some((&texture(&gain), metadata, HDR)),
                    )
                    .unwrap();
                    let idx = ImageIndex::parse(&file).unwrap();
                    assert!(idx.has_derived_alpha() && idx.has_derived_gain());
                    assert_eq!(idx.alpha_image_id(1).unwrap(), Some(6));
                    let (color, plane, associated) = idx.derived_primary_graphs().unwrap();
                    assert_eq!(associated, prem);
                    let plane = plane.unwrap();
                    assert_eq!(plane.root().display_size, color.root().display_size);
                    assert_eq!(plane.root().item.id, 6);
                    assert_eq!(plane.root().inputs, [7]);
                    assert_eq!(plane.root().crop_index, 1);
                    assert_eq!(plane.node(7).unwrap().inputs, [8, 8]);
                    let leaf = &plane.node(8).unwrap().item;
                    assert_eq!(leaf.data, PrimaryItem::parse(&alpha).unwrap().data);
                    assert_eq!(leaf.pixel_depths, Some(&[depth][..]));
                    assert_eq!(leaf.color, None);
                    assert!(leaf.auxiliary_type.is_none());
                    let tone = idx.derived_iso_gain_map().unwrap().unwrap();
                    assert_eq!(tone.image.root().inputs, [3]);
                    assert_eq!(tone.image.node(3).unwrap().inputs, [4]);
                    assert_eq!(
                        tone.image.node(4).unwrap().item.data,
                        PrimaryItem::parse(&gain).unwrap().data
                    );
                    assert_eq!(tone.display_dimensions().unwrap(), (30, 92));
                    assert_eq!(
                        tone.orientation,
                        [Orientation::Rotate(3), Orientation::Mirror(0)]
                    );
                    assert_eq!(tone.crop_index, 1);
                    assert_eq!(
                        (tone.image.root().item.id, tone.id, tone.tmap_id),
                        (2, 2, 5)
                    );
                    assert_eq!(tone.metadata, *metadata);
                    assert_eq!(tone.alternate_color, Some(HDR));
                }
            }
        }
    }
}

#[test]
fn auxiliary_graphs_reject_cycles_wrong_roles_and_shared_descendants() {
    let base = single(true, 1, 60, 184);
    let alpha = single(true, 0, 96, 64);
    let gain = single(true, 0, 96, 64);
    let mux = |a: &[u8], t: &[u8]| {
        mux_derived_with_graphs(
            &[Coded(&base)],
            Some((&mask(a), true)),
            Some((&texture(t), &ONE, HDR)),
        )
    };
    for bad in [single(false, 0, 96, 64), single(true, 1, 96, 64)] {
        assert!(mux(&bad, &gain).is_err());
        assert!(mux(&alpha, &bad).is_err());
    }
    let file = mux(&alpha, &gain).unwrap();
    // Each changed dimg group retains its arity. The two mono packets are
    // identical, so rejecting shared inputs cannot depend on sample values.
    for (from, to) in [(2, 2), (3, 2), (3, 8), (6, 6), (7, 4), (7, 6), (7, 1)] {
        let mut data = file.clone();
        let pos = data
            .windows(6)
            .position(|v| v == [b'd', b'i', b'm', b'g', 0, from])
            .unwrap();
        data[pos + 9] = to;
        assert!(
            ImageIndex::parse(&data)
                .and_then(|idx| idx.derived_iso_gain_map())
                .is_err()
        );
    }
}

#[test]
fn all_renditions_share_expanded_work_limits() {
    let base = single(true, 1, 64, 64);
    let texture = single(true, 0, 64, 64);
    let alpha = single(true, 0, 640, 2112);
    let repeated = |packet| {
        [
            Grid {
                size: (640, 2112),
                inputs: &[2; 330],
                transforms: &[],
            },
            Identity {
                input: 3,
                transforms: &[],
            },
            Coded(packet),
        ]
    };
    let color = repeated(&base);
    let gain = repeated(&texture);
    assert!(mux_derived_with_graphs(&color, Some((&[Coded(&alpha)], false)), None).is_ok());
    assert_eq!(
        mux_derived_with_graphs(&color, None, Some((&gain, &ONE, HDR))),
        Err(ItemError::Limit)
    );
    // A root plus 32 levels on a separate branch is valid: joining two
    // renditions must not charge a fictitious extra level of recursion.
    let mut deep = (2..=33)
        .map(|input| Identity {
            input,
            transforms: &[],
        })
        .collect::<Vec<_>>();
    deep.push(Coded(&texture));
    let file = mux_derived_with_graphs(&[Coded(&base)], Some((&deep, true)), None).unwrap();
    let idx = ImageIndex::parse(&file).unwrap();
    assert!(idx.has_derived_alpha());
    assert!(!idx.has_derived_gain());
    assert_eq!(
        idx.derived_primary_graphs()
            .unwrap()
            .1
            .unwrap()
            .nodes()
            .len(),
        33
    );
}

#[test]
fn reader_charges_shared_descendants_for_every_gain_grid_position() {
    let base = single(true, 1, 64, 64);
    let gain = single(true, 0, 64, 64);
    let size = (256, 5312);
    let mut targets = [2; 332];
    targets[0] = 3;
    let mut file = mux_derived_with_graphs(
        &[
            Grid {
                size,
                inputs: &[2; 332],
                transforms: &[],
            },
            Identity {
                input: 3,
                transforms: &[],
            },
            Coded(&base),
        ],
        None,
        Some((
            &[
                Grid {
                    size,
                    inputs: &targets,
                    transforms: &[],
                },
                Coded(&gain),
                Identity {
                    input: 2,
                    transforms: &[],
                },
            ],
            &ONE,
            HDR,
        )),
    )
    .unwrap();
    // Base: 665 visits. Gain: 334. Tone map: one. Redirecting the
    // second position via the existing identity makes the total 1001.
    let index = ImageIndex::parse(&file).unwrap();
    assert_eq!(index.derived_iso_gain_map().unwrap().unwrap().id, 4);
    let prefix = b"dimg\0\x04\x01\x4c\0\x06\0\x05";
    let at = file
        .windows(prefix.len())
        .position(|s| s == prefix)
        .unwrap();
    file[at + prefix.len() - 1] = 6;
    let index = ImageIndex::parse(&file).unwrap();
    assert!(matches!(
        index.derived_iso_gain_map(),
        Err(ItemError::Limit)
    ));
}
