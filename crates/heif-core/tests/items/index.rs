// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{atom, document, offset};
use heif_core::{ImageIndex, ItemError, ItemReference, PrimaryItem};
use std::borrow::Cow;

fn reference(kind: &[u8; 4], from: u16, targets: &[u16]) -> Vec<u8> {
    let mut payload = from.to_be_bytes().to_vec();
    payload.extend((targets.len() as u16).to_be_bytes());
    for id in targets {
        payload.extend(id.to_be_bytes());
    }
    atom(kind, &[&payload])
}

// The item descriptions are intentionally out of order. HEVC ID 7 is the
// primary. ID 4 is hidden, ID 5 is metadata and ID 6 is protected.
fn collection(groups: &[Vec<u8>]) -> Vec<u8> {
    let mut info = Vec::new();
    for id in [2u8, 7, 1, 3, 4, 5, 6] {
        let kind = match id {
            7 => b"hvc1",
            5 => b"Exif",
            _ => b"av01",
        };
        let header = [2, 0, 0, (id == 4) as u8, 0, id, 0, (id == 6) as u8];
        info.extend(atom(b"infe", &[&header, kind, b"pic\0"]));
    }
    let mut locations = Vec::new();
    let mut associations = Vec::new();
    for id in 1u8..=7 {
        locations.extend([0, id, 0, 1, 0, 0, 0, 1]);
        locations.extend(u32::from(id - 1).to_be_bytes());
        locations.extend(1u32.to_be_bytes());
        let config = if id == 7 { 3 } else { 2 };
        associations.extend([0, id, 2, 1, 0x80 | config]);
    }
    let properties = atom(
        b"ipco",
        &[
            &atom(
                b"ispe",
                &[&[0; 4], &16u32.to_be_bytes(), &12u32.to_be_bytes()],
            ),
            &atom(b"av1C", &[b"\x81\0\x0c\0"]),
            &atom(b"hvcC", &[&[1; 23]]),
        ],
    );
    let ipma = atom(b"ipma", &[&[0; 4], &7u32.to_be_bytes(), &associations]);
    let meta = atom(
        b"meta",
        &[
            &[0; 4],
            &atom(b"hdlr", &[&[0; 8], b"pict", &[0; 13]]),
            &atom(b"iinf", &[&[0; 4], &7u16.to_be_bytes(), &info]),
            &atom(b"pitm", &[&[0; 4], &7u16.to_be_bytes()]),
            &atom(b"iref", &[&[0; 4], &groups.concat()]),
            &atom(b"iloc", &[&[1, 0, 0, 0, 0x44, 0, 0, 7], &locations]),
            &atom(b"iprp", &[&properties, &ipma]),
            &atom(b"idat", &[b"ABCDEFG"]),
        ],
    );
    [atom(b"ftyp", &[b"mif1\0\0\0\0avifheic"]), meta].concat()
}

#[test]
fn identify_roles_and_resolve_individual_images() {
    let file = collection(&[
        reference(b"thmb", 2, &[1, 7]),
        reference(b"auxl", 3, &[7]),
        reference(b"cdsc", 5, &[1]),
    ]);
    let index = ImageIndex::parse(&file).unwrap();
    assert_eq!(index.primary_id(), 7);
    assert_eq!(index.items().len(), 7);
    assert!(index.images().map(|i| i.id).eq([1, 2, 3, 4, 6, 7]));
    assert!(index.top_level_images().map(|i| i.id).eq([1, 6, 7]));
    assert!(index.item(2).unwrap().is_thumbnail);
    assert!(index.item(3).unwrap().is_auxiliary);
    assert!(index.item(4).unwrap().hidden);
    assert!(!index.item(5).unwrap().is_image);
    assert!(index.item(6).unwrap().protected);
    assert!(index.item(8).is_none());
    assert!(index.thumbnails(1).eq([2]));
    assert!(index.thumbnails(7).eq([2]));
    assert!(index.auxiliary_images(7).eq([3]));
    assert!(
        index
            .references()
            .map(|r| (r.from, r.to))
            .eq([(2, 1), (2, 7), (3, 7), (5, 1)])
    );
    let primary = index.primary().unwrap();
    assert_eq!(primary.kind, *b"hvc1");
    assert_eq!(primary.data, PrimaryItem::parse(&file).unwrap().data);
    assert!(primary.has_auxiliary);
    assert!(primary.hevc_config.is_some());
    for id in 1..=4 {
        let image = ImageIndex::parse(&file).unwrap().resolve(id).unwrap();
        assert_eq!(image.kind, *b"av01");
        assert!(image.av1_config.is_some());
        assert!(!image.has_auxiliary);
        assert!(matches!(image.data, Cow::Borrowed(_)));
        assert_eq!(image.data.as_ref(), &[b'A' + id as u8 - 1]);
    }
    for id in [5, 6, 8] {
        assert!(index.resolve(id).is_err());
    }
}

#[test]
fn wide_ids_and_disjoint_extents() {
    let cdsc = atom(
        b"cdsc",
        &[&3u32.to_be_bytes(), b"\0\x01", &70001u32.to_be_bytes()],
    );
    let file = document(&[(5, 2), (0, 3)], &atom(b"iref", &[b"\x01\0\0\0", &cdsc]));
    let index = ImageIndex::parse(&file).unwrap();
    assert_eq!(index.primary_id(), 70001);
    assert!(index.references().eq([ItemReference {
        kind: *b"cdsc",
        from: 3,
        to: 70001
    }]));
    assert!(index.top_level_images().map(|i| i.id).eq([70001]));
    let image = index.resolve(70001).unwrap();
    assert!(matches!(image.data, Cow::Owned(_)));
    assert_eq!(image.data.as_ref(), b"23abc");
    assert_eq!(index.file_with_primary(70001).unwrap(), file);
}

#[test]
fn change_only_the_primary_id_in_a_copy() {
    let file = collection(&[reference(b"thmb", 2, &[1]), reference(b"auxl", 3, &[7])]);
    let index = ImageIndex::parse(&file).unwrap();
    let changed = index.file_with_primary(1).unwrap();
    let mut expected = file.clone();
    let start = offset(&file, b"pitm") + 4;
    expected[start..start + 2].copy_from_slice(&1u16.to_be_bytes());
    assert_eq!(changed, expected);
    assert_eq!(PrimaryItem::parse(&changed).unwrap().data.as_ref(), b"A");
    assert_eq!(PrimaryItem::parse(&file).unwrap().data.as_ref(), b"G");
    for id in [0, 2, 3, 4, 5, 6, 7, 8] {
        assert!(index.file_with_primary(id).is_err());
    }
    let mut wide = collection(&[]);
    let entry = offset(&wide, b"infe");
    wide[entry] = 3;
    wide[entry + 4..entry + 8].copy_from_slice(&70001u32.to_be_bytes());
    wide[entry + 8..entry + 15].copy_from_slice(b"\0\0av01\0");
    let index = ImageIndex::parse(&wide).unwrap();
    assert_eq!(
        index.file_with_primary(70001),
        Err(ItemError::Unsupported("primary id width"))
    );
}

#[test]
fn preserve_extended_headers_and_rewrite_a_four_byte_pitm_field() {
    let mut file = collection(&[]);
    let meta = offset(&file, b"meta") - 8;
    let pitm = offset(&file, b"pitm") - 8;
    let mut extended = 1u32.to_be_bytes().to_vec();
    extended.extend(b"pitm");
    extended.extend(24u64.to_be_bytes());
    extended.extend([1, 0, 0, 0]);
    extended.extend(7u32.to_be_bytes());
    file.splice(pitm..pitm + 14, extended);
    let meta_size = (file.len() - meta) as u32;
    file[meta..meta + 4].copy_from_slice(&meta_size.to_be_bytes());

    let index = ImageIndex::parse(&file).unwrap();
    let changed = index.file_with_primary(1).unwrap();
    let mut expected = file.clone();
    expected[pitm + 20..pitm + 24].copy_from_slice(&1u32.to_be_bytes());
    assert_eq!(changed, expected);
    assert_eq!(PrimaryItem::parse(&changed).unwrap().id, 1);
    assert_eq!(index.primary_id(), 7);
}

#[test]
fn evaluate_item_data_and_dependencies_only_when_selected() {
    let file = collection(&[reference(b"zzzz", 1, &[4])]);
    let index = ImageIndex::parse(&file).unwrap();
    assert_eq!(index.references().next().unwrap().kind, *b"zzzz");
    assert!(index.file_with_primary(1).is_err());

    let mut file = collection(&[reference(b"dimg", 2, &[4, 4])]);
    let pos = offset(&file, b"iloc") + 8 + 8;
    file[pos..pos + 4].copy_from_slice(&99u32.to_be_bytes());
    let index = ImageIndex::parse(&file).unwrap();
    assert_eq!(index.references().count(), 2);
    assert!(index.primary().is_ok());
    assert_eq!(index.resolve(1).unwrap_err(), ItemError::Truncated);
    assert!(matches!(index.resolve(2), Err(ItemError::Unsupported(_))));
    for id in [1, 2] {
        assert!(index.file_with_primary(id).is_err());
    }
    let mut file = collection(&[]);
    let pos = offset(&file, b"av1C");
    file[pos] = 0;
    let index = ImageIndex::parse(&file).unwrap();
    assert!(index.file_with_primary(1).is_err());
    assert_eq!(index.file_with_primary(7).unwrap(), file);
}

#[test]
fn reject_inconsistent_tables_without_changing_primary_only_parsing() {
    for id in [0u16, 1, 7] {
        let mut file = collection(&[]);
        let pos = offset(&file, b"infe") + 4;
        file[pos..pos + 2].copy_from_slice(&id.to_be_bytes());
        assert!(ImageIndex::parse(&file).is_err());
        assert_eq!(PrimaryItem::parse(&file).is_ok(), id != 7);
    }
    for id in [0u16, 4, 5, 8] {
        let mut file = collection(&[]);
        let pos = offset(&file, b"pitm") + 4;
        file[pos..pos + 2].copy_from_slice(&id.to_be_bytes());
        assert!(ImageIndex::parse(&file).is_err());
    }
    for groups in [
        vec![reference(b"auxl", 3, &[3])],
        vec![reference(b"auxl", 9, &[1])],
        vec![reference(b"thmb", 2, &[5])],
        vec![reference(b"thmb", 5, &[1])],
        vec![reference(b"thmb", 2, &[1]), reference(b"thmb", 1, &[7])],
        vec![reference(b"cdsc", 5, &[9])],
        vec![reference(b"cdsc", 5, &[])],
        vec![atom(b"cdsc", &[b"\0\x05\0\x01\0"])],
        vec![atom(b"cdsc", &[b"\0\x05\0\x01\0\x01\0"])],
    ] {
        assert!(ImageIndex::parse(&collection(&groups)).is_err());
    }
    for groups in [
        vec![reference(b"cdsc", 5, &[1; 1001])],
        vec![reference(b"cdsc", 5, &[1]); 1001],
    ] {
        assert_eq!(
            ImageIndex::parse(&collection(&groups)).unwrap_err(),
            ItemError::Limit
        );
    }
}
