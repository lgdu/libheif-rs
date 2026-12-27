// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{ImageIndex, PrimaryItem, offset, single};
use heif_core::{ImageCollection, StillEdits, TiledFields, av1::LayerIndex, mux_tiled};

#[test]
fn experimental_offsets_sizes_and_edge_tiles() {
    for av1 in [true, false] {
        let first = single(av1, 1, 64, 64);
        let mut second = first.clone();
        *second.last_mut().unwrap() ^= 1;
        let data = |f| PrimaryItem::parse(f).unwrap().data.into_owned();
        for offset_bits in [32, 40, 48, 64] {
            for size_bits in [0, 24, 32, 64] {
                for sequential in [false, true] {
                    let fields = TiledFields {
                        offset_bits,
                        size_bits,
                        sequential,
                    };
                    let file = mux_tiled(&[&first, &second, &first, &second], (93, 101), fields);
                    if size_bits == 0 && !sequential {
                        assert!(file.is_err());
                        continue;
                    }
                    let file = file.unwrap();
                    let index = ImageIndex::parse(&file).unwrap();
                    let layout = index.tiled_layout(1).unwrap();
                    assert_eq!(layout.display_size, (93, 101));
                    assert_eq!((layout.columns, layout.rows), (2, 2));
                    assert_eq!(
                        (layout.offset_bits, layout.size_bits),
                        (offset_bits, size_bits)
                    );
                    assert_eq!(layout.sequential, sequential);
                    for (x, y, src) in [
                        (1, 1, &second),
                        (0, 0, &first),
                        (0, 1, &first),
                        (1, 0, &second),
                    ] {
                        let item = index.tiled_item(1, x, y).unwrap();
                        assert_eq!(item.data.as_ref(), data(src));
                        assert!(matches!(item.data, std::borrow::Cow::Borrowed(_)));
                        assert_eq!((item.width, item.height), (64, 64));
                    }
                    assert!(index.tiled_item(1, 2, 0).is_err());
                    assert!(index.tiled_item(1, 0, 2).is_err());
                }
            }
        }
    }
}

#[test]
fn tiled_layout_does_not_read_unrequested_siblings() {
    let a = single(true, 1, 64, 64);
    let b = single(false, 1, 64, 64);
    assert!(mux_tiled(&[&a, &b], (128, 64), TiledFields::default()).is_err());
    assert!(mux_tiled(&[&a], (128, 64), TiledFields::default()).is_err());
    let mut file = mux_tiled(&[&a, &a], (128, 64), TiledFields::default()).unwrap();
    let table = offset(&file, b"mdat");
    file[table..table + 8].fill(0);
    let index = ImageIndex::parse(&file).unwrap();
    assert_eq!(index.tiled_layout(1).unwrap().columns, 2);
    assert!(index.tiled_item(1, 0, 0).is_err());
    assert!(index.tiled_item(1, 1, 0).is_ok());
}

#[test]
fn pyramid_groups_preserve_input_ids_sort_by_size_and_choose_resolution() {
    for av1 in [true, false] {
        let large = single(av1, 1, 512, 256);
        let small = single(av1, 1, 128, 64);
        let medium = single(av1, 1, 256, 128);
        let files = [large.as_slice(), small.as_slice(), medium.as_slice()];
        let collection = ImageCollection::new(&files, 2).unwrap();
        let file = collection.write_pyramid(&[1, 3, 2]).unwrap();
        let index = ImageIndex::parse(&file).unwrap();
        assert_eq!(index.primary_id(), 2);
        let groups = index.pyramids().unwrap();
        assert_eq!(groups.len(), 1);
        let group = &groups[0];
        assert_eq!(
            (group.id, group.tile_width, group.tile_height),
            (1, 512, 256)
        );
        let ids: Vec<_> = group
            .layers
            .iter()
            .map(|l| (l.id, l.binning, l.rows, l.columns))
            .collect();
        assert_eq!(ids, [(2, 4, 1, 1), (3, 2, 1, 1), (1, 1, 1, 1)]);
        for (size, expected) in [((0, 0), 2), ((129, 64), 3), ((50, 129), 1), ((999, 999), 1)] {
            assert_eq!(index.select_pyramid_layer(1, size).unwrap().id, expected);
        }
        assert!(index.select_pyramid_layer(2, (1, 1)).is_err());
        for (id, file) in (1..).zip(files) {
            assert_eq!(
                index.resolve(id).unwrap().data,
                PrimaryItem::parse(file).unwrap().data
            );
        }
        assert_eq!(
            index
                .references()
                .filter(|r| &r.kind == b"base" && r.to == 1)
                .count(),
            2
        );
        assert!(collection.write_pyramid(&[]).is_err());
        assert!(collection.write_pyramid(&[1, 1]).is_err());
        assert!(collection.write_pyramid(&[3, 4]).is_err());
    }
}

#[test]
fn disjoint_pyramids_and_failed_edits_keep_existing_groups() {
    let large = single(true, 1, 128, 128);
    let small = single(true, 1, 64, 64);
    let images = ImageCollection::new(&[&small, &large, &small, &large], 2).unwrap();
    let mut edits = StillEdits::default();
    for (ids, expected) in [([1, 2], 1), ([3, 4], 2)] {
        let file = images.write_with_items(&edits).unwrap();
        let index = ImageIndex::parse(&file).unwrap();
        assert_eq!(edits.add_pyramid(&index, &ids).unwrap(), expected);
        assert!(edits.add_pyramid(&index, &ids).is_err());
    }
    let file = images.write_with_items(&edits).unwrap();
    let index = ImageIndex::parse(&file).unwrap();
    assert_eq!(index.pyramids().unwrap().len(), 2);
    assert_eq!(index.resolve(1).unwrap().width, 64);
    assert_eq!(index.resolve(3).unwrap().width, 64);
}

#[test]
fn av1_index_lengths_round_trip_and_match_the_packet() {
    for lengths in [
        &[7][..],
        &[5, 7],
        &[65535, 65536, 5],
        &[65536, 65537, 2, 100],
    ] {
        let layers = LayerIndex::new(lengths).unwrap();
        let n = lengths.iter().sum::<u32>() as usize;
        let data = layers.to_payload();
        assert_eq!(LayerIndex::parse(&data, n).unwrap(), layers);
        assert_eq!(layers.prefix_len(lengths.len() as u8 - 1).unwrap(), n);
        assert!(layers.prefix_len(lengths.len() as u8).is_err());
    }
    assert!(LayerIndex::new(&[1, 0]).is_err());
    assert!(LayerIndex::parse(&[0, 0, 1, 0, 0, 0, 4], 5).is_err());
    assert!(LayerIndex::parse(&[0, 0, 1, 0, 0, 0, 0], 1).is_err());
    assert!(LayerIndex::parse(&[2, 0, 0, 0, 0, 0, 0], 1).is_err());
}

#[test]
fn av1_cumulative_boundaries_require_exact_spatial_frames() {
    // Three FRAME OBUs with extension IDs 0, 1 and 2.
    let packet = [0x36, 0, 1, 0, 0x36, 8, 1, 0, 0x36, 16, 5, 0, 0, 0, 0, 0];
    let raw = LayerIndex::new(&[4, 8, 4]).unwrap();
    assert!(raw.validate(&packet).is_err());
    let corrected = raw.checked(&packet).unwrap();
    assert_eq!(corrected.lengths(), &[4, 4, 8]);
    assert_eq!(corrected.checked(&packet).unwrap(), corrected);
    assert!(
        LayerIndex::new(&[4, 9, 3])
            .unwrap()
            .checked(&packet)
            .is_err()
    );
    let mut wrong_id = packet;
    wrong_id[9] = 8;
    assert!(raw.checked(&wrong_id).is_err());
}

#[test]
fn legacy_tiled_configuration_is_an_item_property() {
    let tile = single(true, 1, 64, 64);
    let mut file = mux_tiled(&[&tile], (59, 59), TiledFields::default()).unwrap();
    // v1 ends just before the property count. Promote av1C from the
    // template to ipco without changing mdat or any iloc offsets.
    let start = offset(&file, b"tilC");
    let end = offset(&file, b"ispe") - 8;
    assert_eq!(&file[start + 22..start + 26], b"av1C");
    file[start] = 1;
    file[start - 8..start - 4].copy_from_slice(&25u32.to_be_bytes());
    file.copy_within(start + 18..start + 30, start + 17);
    let free = start + 29;
    file[free..free + 4].copy_from_slice(&((end - free) as u32).to_be_bytes());
    file[free + 4..free + 8].copy_from_slice(b"free");
    let ipma = offset(&file, b"ipma");
    file[ipma + 11..ipma + 14].copy_from_slice(&[0x81, 0x84, 0x82]);
    let index = ImageIndex::parse(&file).unwrap();
    let selected = index.tiled_item(1, 0, 0).unwrap();
    let first = PrimaryItem::parse(&tile).unwrap();
    assert_eq!(selected.av1_config, first.av1_config);
    assert_eq!(selected.data, first.data);
}
