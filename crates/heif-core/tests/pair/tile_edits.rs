// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{
    gain::{HDR, ONE},
    offset, picture, single,
};
use heif_core::{
    DerivedItem::{self, Coded, Grid, Identity},
    GridTransform::Mirror,
    ImageIndex, ItemError, PrimaryItem, RegionWriter, TiledFields, mux_derived,
    mux_derived_with_graphs, mux_tiled, mux_tiled_with_alpha,
};
use std::borrow::Cow;

#[test]
fn variable_size_colour_and_alpha_preserve_all_directory_layouts() {
    for av1 in [true, false] {
        let image = single(av1, 1, 64, 64);
        let mask = picture(av1, 0, 64, 64, 10, true);
        for offset_bits in [32, 40, 48, 64] {
            for (size_bits, sequential) in [(0, true), (24, false), (32, true), (64, false)] {
                let fields = TiledFields {
                    offset_bits,
                    size_bits,
                    sequential,
                };
                let file = mux_tiled_with_alpha(
                    &[image.as_slice(); 4],
                    &[mask.as_slice(); 4],
                    (123, 119),
                    fields,
                    true,
                )
                .unwrap();
                let original = ImageIndex::parse(&file).unwrap();
                let mut writer = RegionWriter::new(&file).unwrap();
                let mut a = original.tiled_item(1, 1, 1).unwrap();
                let mut b = original.tiled_item(2, 1, 1).unwrap();
                a.data = Cow::Borrowed(&[9; 12]);
                b.data = Cow::Borrowed(&[8; 18]);
                // A failed replacement must leave the coordinate available.
                assert!(writer.replace_tile(2, &[(1, 1)], &a).is_err());
                assert!(writer.replace_tile(1, &[(0, 1), (0, 0)], &a).is_err());
                assert!(writer.replace_tile(2, &[(2, 0)], &b).is_err());
                writer.replace_tile(1, &[(1, 1)], &a).unwrap();
                writer.replace_tile(2, &[(1, 1)], &b).unwrap();
                assert!(writer.replace_tile(1, &[(1, 1)], &a).is_err());
                // Updating an earlier packet changes all later offsets.
                writer.replace_tile(1, &[(0, 0)], &a).unwrap();
                let result = writer.write().unwrap();
                let parsed = ImageIndex::parse(&result).unwrap();
                assert_eq!(parsed.alpha_image_id(1).unwrap(), Some(2));
                assert!(parsed.references().eq(original.references()));
                for (id, edited) in [(1, &a.data), (2, &b.data)] {
                    let layout = parsed.tiled_layout(id).unwrap();
                    assert_eq!(
                        (layout.offset_bits, layout.size_bits, layout.sequential),
                        (offset_bits, size_bits, sequential)
                    );
                    assert_eq!(layout.visible_tile_size(1, 1).unwrap(), (59, 55));
                    for (x, y) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
                        let expected = if (x, y) == (1, 1) || (x, y, id) == (0, 0, 1) {
                            edited.clone()
                        } else {
                            original.tiled_item(id, x, y).unwrap().data
                        };
                        assert_eq!(parsed.tiled_item(id, x, y).unwrap().data, expected);
                    }
                }
            }
        }
    }
}

fn layer(file: &[u8]) -> [DerivedItem<'_>; 5] {
    [
        Grid {
            size: (128, 64),
            inputs: &[2],
            transforms: &[],
        },
        Identity {
            input: 3,
            transforms: &[Mirror(0)],
        },
        Grid {
            size: (128, 64),
            inputs: &[4, 5],
            transforms: &[],
        },
        Coded(file),
        Coded(file),
    ]
}

#[test]
fn nested_paths_follow_storage_order_preserve_gain_and_coverage() {
    for av1 in [true, false] {
        let image = single(av1, 1, 64, 64);
        let mask = picture(av1, 0, 64, 64, 10, true);
        let gain = single(av1, 0, 64, 64);
        let file = mux_derived_with_graphs(
            &layer(&image),
            Some((&layer(&mask), true)),
            Some((&layer(&gain), &ONE, HDR)),
        )
        .unwrap();
        let index = ImageIndex::parse(&file).unwrap();
        let tone = index.derived_iso_gain_map().unwrap().unwrap();
        let alpha = index.alpha_image_id(1).unwrap().unwrap();
        // An additional master can be represented by a second group of
        // either child-to-master reference kind. prem is not another master.
        for kind in [*b"auxl", *b"thmb"] {
            let shared = RegionWriter::new(&file)
                .unwrap()
                .write_with_reference(kind, alpha, &[tone.id])
                .unwrap();
            let mut writer = RegionWriter::new(&shared).unwrap();
            let donor = index.resolve(alpha + 3).unwrap();
            assert_eq!(
                writer.replace_tile(alpha, &[(0, 0), (0, 0)], &donor),
                Err(ItemError::Unsupported("shared tile path"))
            );
        }
        let mut writer = RegionWriter::new(&file).unwrap();
        let layers = [(1, 1), (tone.id, 2), (alpha, 3)];
        for (root, sample) in layers {
            let mut donor = index.resolve(root + 3).unwrap();
            donor.data = Cow::Owned(vec![sample; 8]);
            for path in [
                &[][..],
                &[(0, 0)],
                &[(0, 0), (2, 0)],
                &[(0, 0), (1, 0), (0, 0)],
            ] {
                assert!(writer.replace_tile(root, path, &donor).is_err());
            }
            writer
                .replace_tile(root, &[(0, 0), (1, 0)], &donor)
                .unwrap();
        }
        let result = writer.write().unwrap();
        let parsed = ImageIndex::parse(&result).unwrap();
        assert!(parsed.references().eq(index.references()));
        assert_eq!(parsed.items(), index.items());
        assert!(parsed.derived_primary_graphs().unwrap().2);
        assert_eq!(parsed.iso_rendition_order().unwrap().is_some(), av1);
        assert_eq!(
            parsed.iso_rendition_order().unwrap(),
            index.iso_rendition_order().unwrap()
        );
        let map = parsed.derived_iso_gain_map().unwrap().unwrap();
        assert_eq!(map.metadata, tone.metadata);
        assert_eq!(map.alternate_color, tone.alternate_color);
        for (root, sample) in layers {
            assert_eq!(
                parsed.resolve(root + 3).unwrap().data,
                index.resolve(root + 3).unwrap().data
            );
            assert_eq!(
                parsed.resolve(root + 4).unwrap().data.as_ref(),
                &[sample; 8]
            );
            assert_eq!(
                parsed
                    .selected_derived_graphs(root)
                    .unwrap()
                    .0
                    .node(root + 1)
                    .unwrap()
                    .orientation,
                [heif_core::Orientation::Mirror(0)]
            );
        }
    }
}

#[test]
fn no_implicit_replacement_of_other_placements() {
    let image = single(true, 1, 64, 64);
    let file = mux_derived(&[
        Grid {
            size: (256, 64),
            inputs: &[2, 2],
            transforms: &[],
        },
        Identity {
            input: 3,
            transforms: &[],
        },
        Grid {
            size: (128, 64),
            inputs: &[4, 5],
            transforms: &[],
        },
        Coded(&image),
        Coded(&image),
    ])
    .unwrap();
    let mut writer = RegionWriter::new(&file).unwrap();
    let donor = PrimaryItem::parse(&image).unwrap();
    assert_eq!(
        writer.replace_tile(1, &[(0, 0)], &donor),
        Err(ItemError::Unsupported("shared tile path"))
    );
    // Grid 3 has only one immediate parent, but that parent is placed twice.
    assert_eq!(
        writer.replace_tile(3, &[(0, 0)], &donor),
        Err(ItemError::Unsupported("interior tile path"))
    );
    let wrong = single(false, 1, 64, 64);
    let mut tiled = mux_tiled(&[&image, &image], (128, 64), TiledFields::default()).unwrap();
    let start = offset(&tiled, b"mdat");
    tiled[start..start + 8].fill(0);
    let mut writer = RegionWriter::new(&tiled).unwrap();
    assert!(
        writer
            .replace_tile(1, &[(1, 0)], &PrimaryItem::parse(&wrong).unwrap())
            .is_err()
    );
    writer.replace_tile(1, &[(1, 0)], &donor).unwrap();
    // The editor must never emit an output with an invalid sibling.
    assert!(writer.write().is_err());
}

#[test]
fn preserve_group_payloads_and_refuse_unresolved_entities() {
    let image = single(true, 1, 64, 64);
    let gain = single(true, 0, 64, 64);
    let iso =
        mux_derived_with_graphs(&layer(&image), None, Some((&layer(&gain), &ONE, HDR))).unwrap();
    let large = single(true, 1, 128, 128);
    let pyramid = heif_core::ImageCollection::new(&[&image, &large], 2)
        .unwrap()
        .write_pyramid(&[1, 2])
        .unwrap();
    for (src, tag) in [(iso, b"altr"), (pyramid, b"pymd")] {
        let group = |file: &[u8]| {
            let start = offset(file, b"grpl");
            let size = u32::from_be_bytes(file[start - 8..start - 4].try_into().unwrap()) as usize;
            file[start..start + size - 8].to_vec()
        };
        let mut writer = RegionWriter::new(&src).unwrap();
        let result = writer.write_with_name(1, b"edited").unwrap();
        assert_eq!(group(&src), group(&result));
        let a = ImageIndex::parse(&src).unwrap();
        let b = ImageIndex::parse(&result).unwrap();
        assert_eq!(a.pyramids().unwrap(), b.pyramids().unwrap());
        assert_eq!(
            a.iso_rendition_order().unwrap(),
            b.iso_rendition_order().unwrap()
        );
        assert!(a.references().eq(b.references()));
        for item in a.items().iter().filter(|v| &v.kind != b"iden") {
            assert_eq!(
                a.raw_item_data(item.id, 4096).unwrap(),
                b.raw_item_data(item.id, 4096).unwrap()
            );
        }
        writer
            .add_metadata_block(1, *b"test", b"", b"", vec![1])
            .unwrap();
        assert!(writer.write().is_err());
        let pos = offset(&src, tag);
        for (field, value) in [
            (pos - 4, *b"xxxx"),
            (pos + 4, [0; 4]),
            (pos + 12, [255; 4]),
            (pos + 16, src[pos + 12..pos + 16].try_into().unwrap()),
        ] {
            let mut invalid = src.clone();
            invalid[field..field + 4].copy_from_slice(&value);
            assert!(RegionWriter::new(&invalid).is_err());
        }
    }
}
