// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{atom, offset};
use heif_core::{DerivedImage, Grid, ImageIndex, ItemError, Orientation};

pub(super) type Entry<'a> = (&'a [u8; 4], (u16, u16), &'a [u8], Vec<u16>);

pub(super) fn link(kind: &[u8; 4], id: u16, inputs: &[u16]) -> Vec<u8> {
    let mut references = id.to_be_bytes().to_vec();
    references.extend((inputs.len() as u16).to_be_bytes());
    for target in inputs {
        references.extend(target.to_be_bytes());
    }
    atom(kind, &[&references])
}

// Single row grids, identity images without locations, and one shared idat.
// Item 1 is primary and item 2 is a second top-level image.
pub(super) fn file(entries: &[Entry<'_>], extra: &[u8], packet: &[u8]) -> Vec<u8> {
    let mut info = Vec::new();
    let mut refs = Vec::new();
    let mut props = Vec::new();
    let mut associations = Vec::new();
    let mut locations = Vec::new();
    let mut data = Vec::new();
    let aperture: Vec<u8> = [2i32, 1, 5, 1, 0, 1, 0, 1]
        .into_iter()
        .flat_map(i32::to_be_bytes)
        .collect();
    props.extend(atom(b"irot", &[&[1]]));
    props.extend(atom(b"clap", &[&aperture]));
    props.extend(atom(b"imir", &[&[1]]));
    props.extend(atom(b"colr", &[b"profexample"]));
    props.extend(atom(b"colr", &[b"nclx\0\x01\0\x0d\0\x06\x80"]));
    props.extend(atom(
        b"auxC",
        &[&[0; 4], b"urn:mpeg:mpegB:cicp:systems:auxiliary:alpha\0"],
    ));
    for (i, &(kind, (w, h), ops, ref inputs)) in entries.iter().enumerate() {
        let id = i as u16 + 1;
        info.extend(atom(
            b"infe",
            &[
                &[2, 0, 0, u8::from(id > 2)],
                &id.to_be_bytes(),
                &[0, 0],
                kind,
                &[0],
            ],
        ));
        if !inputs.is_empty() {
            refs.extend(link(b"dimg", id, inputs));
        }
        props.extend(atom(
            b"ispe",
            &[
                &[0; 4],
                &u32::from(w).to_be_bytes(),
                &u32::from(h).to_be_bytes(),
            ],
        ));
        associations.extend(id.to_be_bytes());
        associations.extend([ops.len() as u8 + 1, id as u8 + 6]);
        associations.extend(ops);
        if kind == b"iden" {
            continue;
        }
        let start = data.len();
        if kind == b"grid" {
            data.extend([0, 0, 0, (inputs.len() - 1) as u8]);
            data.extend(w.to_be_bytes());
            data.extend(h.to_be_bytes());
        } else {
            data.extend(packet);
        }
        locations.extend(id.to_be_bytes());
        locations.extend([0, 1, 0, 0, 0, 1]);
        locations.extend((start as u32).to_be_bytes());
        locations.extend(((data.len() - start) as u32).to_be_bytes());
    }
    let count = entries.len() as u16;
    let located = (locations.len() / 16) as u16;
    let meta = atom(
        b"meta",
        &[
            &[0; 4],
            &atom(b"hdlr", &[&[0; 8], b"pict", &[0; 13]]),
            &atom(b"pitm", &[&[0; 4], &1u16.to_be_bytes()]),
            &atom(b"iinf", &[&[0; 4], &count.to_be_bytes(), &info]),
            &atom(b"iref", &[&[0; 4], &refs, extra]),
            &atom(
                b"iloc",
                &[&[1, 0, 0, 0, 0x44, 0], &located.to_be_bytes(), &locations],
            ),
            &atom(
                b"iprp",
                &[
                    &atom(b"ipco", &[&props]),
                    &atom(
                        b"ipma",
                        &[&[0; 4], &u32::from(count).to_be_bytes(), &associations],
                    ),
                ],
            ),
            &atom(b"idat", &[&data]),
        ],
    );
    [atom(b"ftyp", &[b"mif1\0\0\0\0mif1"]), meta].concat()
}

#[test]
fn postorder_keeps_shared_nodes_and_applies_each_transform_once() {
    for codec in [b"hvc1", b"av01"] {
        let bytes = file(
            &[
                (b"grid", (9, 2), &[1, 4, 5], vec![2, 2]),
                (b"iden", (2, 5), &[1], vec![3]),
                (b"grid", (7, 2), &[1, 2, 3], vec![4, 4]),
                (codec, (4, 2), &[], vec![]),
            ],
            &[],
            b"sample",
        );
        assert!(Grid::parse(&bytes).is_err());
        let graph = DerivedImage::parse(&bytes).unwrap();
        let root = graph.root();
        assert_eq!(root.display_size, (2, 9));
        assert_eq!((root.rows, root.columns), (1, 2));
        assert_eq!(root.inputs, [2, 2]);
        assert_eq!(root.icc_profile, Some(b"example".as_slice()));
        assert!(root.item.color.unwrap().full_range);
        assert_eq!(
            graph.nodes().iter().map(|n| n.item.id).collect::<Vec<_>>(),
            [4, 3, 2, 1]
        );
        assert!(graph.node(2).unwrap().item.data.is_empty());
        let nested = graph.node(3).unwrap();
        assert_eq!(nested.display_size, (2, 5));
        assert_eq!(nested.crop_index, 1);
        assert_eq!(
            nested.orientation,
            [Orientation::Rotate(1), Orientation::Mirror(1)]
        );
        assert_eq!(graph.node(4).unwrap().item.data.as_ref(), b"sample");
        let index = ImageIndex::parse(&bytes).unwrap();
        let selected = index.derived_image(2).unwrap();
        assert_eq!(selected.root().display_size, (5, 2));
        assert!(selected.node(1).is_none());
        assert!(index.derived_image(3).is_err());
    }
}

#[test]
fn rejects_bad_roles_references_and_dimensions() {
    let mut entries: [Entry<'_>; 4] = [
        (b"grid", (8, 2), &[], vec![2, 3]),
        (b"iden", (4, 2), &[], vec![4]),
        (b"av01", (4, 2), &[], vec![]),
        (b"av01", (4, 2), &[], vec![]),
    ];
    let parse = |entries: &[Entry<'_>], extra: &[u8]| {
        DerivedImage::parse(&file(entries, extra, b"x")).map(|_| ())
    };
    assert_eq!(parse(&entries, &[]), Ok(()));
    for (kind, from, to) in [
        (b"thmb", 2, 1),
        (b"auxl", 4, 1),
        (b"base", 3, 4),
        (b"prem", 2, 3),
        (b"dimg", 2, 4),
        (b"dimg", 4, 3),
    ] {
        assert!(parse(&entries, &link(kind, from, &[to])).is_err());
    }
    for children in [vec![], vec![1], vec![4, 4]] {
        entries[1].3 = children;
        assert!(parse(&entries, &[]).is_err());
    }
    entries[1].3 = vec![4];
    for (id, entry) in [
        (0, (b"grid", (9, 2), &[][..], vec![2, 3])),
        (1, (b"iden", (2, 4), &[], vec![4])),
        (2, (b"hvc1", (4, 2), &[], vec![])),
        (2, (b"av01", (4, 2), &[1], vec![])),
    ] {
        let mut invalid = entries.clone();
        invalid[id] = entry;
        assert!(parse(&invalid, &[]).is_err());
    }
    let mut invalid = file(&entries, &[], b"x");
    let start = offset(&invalid, b"idat");
    invalid[start + 3] = 0;
    assert!(DerivedImage::parse(&invalid).is_err());
}

#[test]
fn bounds_depth_transforms_and_pixels_on_every_path() {
    let parse = |depth: u16, side, mirror: bool| {
        let mut entries: Vec<Entry<'_>> = (1..=depth)
            .map(|id| (b"iden", (side, side), &[3][..], vec![id + 1]))
            .collect();
        entries.push((
            b"hvc1",
            (side, side),
            if mirror { &[3] } else { &[] },
            vec![],
        ));
        DerivedImage::parse(&file(&entries, &[], b"x")).map(|_| ())
    };
    assert_eq!(parse(32, 8, false), Ok(()));
    assert_eq!(parse(33, 8, false), Err(ItemError::Limit));
    assert_eq!(parse(32, 8, true), Err(ItemError::Limit));
    assert_eq!(parse(1, 12000, false), Err(ItemError::Limit));
    assert_eq!(parse(4, 11000, false), Err(ItemError::Limit));
}

#[test]
fn checks_longer_paths_to_already_resolved_subtrees() {
    // The first grid slot resolves the chain from item 2 to its coded leaf.
    // The second reuses that chain through one extra identity.
    let parse = |depth: u16| {
        let via = depth + 3;
        let mut entries: Vec<Entry<'_>> = vec![(b"grid", (8, 2), &[], vec![2, via])];
        for id in 2..=depth + 1 {
            entries.push((b"iden", (4, 2), &[], vec![id + 1]));
        }
        entries.push((b"hvc1", (4, 2), &[], vec![]));
        entries.push((b"iden", (4, 2), &[], vec![2]));
        DerivedImage::parse(&file(&entries, &[], b"x")).map(|_| ())
    };
    assert_eq!(parse(30), Ok(()));
    assert_eq!(parse(31), Err(ItemError::Limit));
}

#[test]
fn counts_expanded_visits_and_bytes_even_when_packets_are_shared() {
    let parse = |depth: u16, bytes| {
        let mut entries: Vec<Entry<'_>> = (1..=depth)
            .map(|id| {
                (
                    b"grid",
                    (1 << (1 + depth - id), 1),
                    &[][..],
                    vec![id + 1; 2],
                )
            })
            .collect();
        entries.push((b"av01", (1, 1), &[], vec![]));
        DerivedImage::parse(&file(&entries, &[], &vec![0; bytes])).map(|_| ())
    };
    assert_eq!(parse(8, 1), Ok(())); // 511 visits
    assert_eq!(parse(9, 1), Err(ItemError::Limit)); // 1023 visits
    assert_eq!(parse(8, 1 << 20), Err(ItemError::Limit)); // 256 MiB plus grids
}
