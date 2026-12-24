// SPDX-License-Identifier: LGPL-3.0-or-later
//! Hand-built idat fixtures independent of the overlay writer.
use super::derived::{Entry, file, link};
use super::offset;
use heif_core::{
    ImageIndex, ItemError, MAX_OVERLAY_LAYERS, Orientation, OverlayImage, OverlayLayer,
};

fn descriptor(wide: bool, offsets: &[(i32, i32)]) -> Vec<u8> {
    let mut packet = vec![0, u8::from(wide), 0, 1, 0x80, 0, 0xbe, 0xef, 0xff, 0xff];
    for value in [9, 4]
        .into_iter()
        .chain(offsets.iter().flat_map(|&(x, y)| [x, y]))
    {
        if wide {
            packet.extend(value.to_be_bytes());
        } else {
            packet.extend(i16::try_from(value).unwrap().to_be_bytes());
        }
    }
    packet
}

#[test]
fn signed_offsets_in_dimg_order_and_independent_transforms() {
    for kind in [b"av01", b"hvc1"] {
        for (wide, lo, hi) in [(false, -32768, 32767), (true, i32::MIN, i32::MAX)] {
            let bytes = file(
                &[
                    (b"iovl", (9, 4), &[1, 2, 3, 4], vec![3, 2, 3]),
                    (kind, (4, 2), &[1], vec![]),
                    (kind, (6, 3), &[3], vec![]),
                ],
                &[],
                &descriptor(wide, &[(lo, hi), (-3, 4), (0, -1)]),
            );
            let index = ImageIndex::parse(&bytes).unwrap();
            let overlay = index.overlay_image(1).unwrap();
            assert_eq!(
                overlay.layers,
                [
                    OverlayLayer {
                        id: 3,
                        x: lo,
                        y: hi
                    },
                    OverlayLayer { id: 2, x: -3, y: 4 },
                    OverlayLayer { id: 3, x: 0, y: -1 },
                ]
            );
            assert_eq!(overlay.background, [1, 32768, 0xbeef, 65535]);
            assert_eq!(
                overlay.orientation,
                [Orientation::Rotate(1), Orientation::Mirror(1)]
            );
            assert_eq!(overlay.crop_index, 1);
            assert_eq!(overlay.icc_profile, Some(b"example".as_slice()));
            assert_eq!(overlay.display_size, (2, 5));
            assert_eq!(overlay.node(2).unwrap().display_size, (2, 4));
            assert_eq!(
                overlay.node(3).unwrap().orientation,
                [Orientation::Mirror(1)]
            );
            assert!(overlay.node(0).is_none());
            assert_eq!(overlay.codec(), *kind);
            assert!(index.overlay_image(2).is_err());
            assert!(index.derived_image(1).is_err());
        }
    }
}

#[test]
fn overlay_resolves_an_opaque_hidden_subtree_once_for_multiple_placements() {
    let bytes = file(
        &[
            (b"iovl", (9, 4), &[], vec![3, 3]),
            (b"av01", (4, 2), &[], vec![]),
            (b"iden", (2, 7), &[3], vec![4]),
            (b"grid", (7, 2), &[1], vec![2, 2]),
        ],
        &[],
        &descriptor(false, &[(0, 0), (1, 1)]),
    );
    let mut overlay = OverlayImage::parse(&bytes).unwrap();
    assert_eq!(overlay.node(3).unwrap().display_size, (2, 7));
    assert_eq!(overlay.derived(3).unwrap().nodes().len(), 3);
    assert!(overlay.derived(4).is_none());
    let graph = overlay.take_derived(3).unwrap();
    assert_eq!(graph.root().item.id, 3);
    assert_eq!(graph.node(4).unwrap().inputs, [2, 2]);
    assert!(overlay.node(4).is_none());
    assert!(overlay.take_derived(3).is_none());
    assert!(ImageIndex::parse(&bytes).unwrap().derived_image(3).is_err());
}

#[test]
fn shared_alpha_is_matched_by_role_and_display_size() {
    let mut entries: [Entry<'_>; 4] = [
        (b"iovl", (9, 4), &[], vec![2, 3, 2]),
        (b"hvc1", (4, 2), &[1], vec![]),
        (b"hvc1", (2, 4), &[], vec![]),
        (b"hvc1", (2, 4), &[6], vec![]),
    ];
    let links = [link(b"auxl", 4, &[2, 3]), link(b"prem", 2, &[4])].concat();
    let packet = descriptor(false, &[(0, 0); 3]);
    let bytes = file(&entries, &links, &packet);
    let overlay = OverlayImage::parse(&bytes).unwrap();
    assert_eq!(
        (overlay.alpha_id(2), overlay.alpha_id(3)),
        (Some(4), Some(4))
    );
    assert!(overlay.premultiplied(2));
    assert!(!overlay.premultiplied(3));
    assert!(overlay.node(2).unwrap().item.has_auxiliary);
    assert_eq!(overlay.node(4).unwrap().display_size, (2, 4));
    for bad in [
        link(b"prem", 3, &[2]),
        link(b"auxl", 4, &[2]),
        link(b"prem", 2, &[4]),
        link(b"dimg", 4, &[3]),
        link(b"auxl", 4, &[1]),
        link(b"thmb", 2, &[3]),
    ] {
        assert!(
            OverlayImage::parse(&file(&entries, &[links.clone(), bad].concat(), &packet)).is_err()
        );
    }
    entries[0].3 = vec![2, 3, 4]; // A previously resolved mask cannot become a colour input.
    assert!(OverlayImage::parse(&file(&entries, &links, &packet)).is_err());
    entries[0].3 = vec![2, 3, 2];
    entries[3].1 = (4, 2);
    assert!(OverlayImage::parse(&file(&entries, &links, &packet)).is_err());
}

#[test]
fn rejects_invalid_descriptors_references_and_roles() {
    let entries: [Entry<'_>; 3] = [
        (b"iovl", (9, 4), &[], vec![2, 3]),
        (b"av01", (2, 4), &[], vec![]),
        (b"av01", (2, 4), &[], vec![]),
    ];
    let packet = descriptor(false, &[(1, 2); 2]);
    for size in 1..packet.len() {
        assert!(OverlayImage::parse(&file(&entries, &[], &packet[..size])).is_err());
    }
    for (i, v) in [(0, 1), (1, 2), (11, 0), (13, 5)] {
        let mut invalid = packet.clone();
        invalid[i] = v;
        assert!(OverlayImage::parse(&file(&entries, &[], &invalid)).is_err());
    }
    let mut extra = packet.clone();
    extra.push(0);
    assert!(OverlayImage::parse(&file(&entries, &[], &extra)).is_err());
    for bad in [
        link(b"dimg", 1, &[2]),
        link(b"base", 1, &[2]),
        link(b"dimg", 2, &[1]),
        link(b"prem", 2, &[3]),
    ] {
        assert!(OverlayImage::parse(&file(&entries, &bad, &packet)).is_err());
    }
    for kind in [b"hvc1", b"iovl", b"mime"] {
        let mut bad = entries.clone();
        bad[2].0 = kind;
        assert!(OverlayImage::parse(&file(&bad, &[], &packet)).is_err());
    }
    let mut protected = file(&entries, &[], &packet);
    let pos = offset(&protected, b"infe") + 7;
    protected[pos] = 1;
    assert!(OverlayImage::parse(&protected).is_err());
}

#[test]
fn repeated_inputs_consume_the_full_work_budget() {
    let parse = |n: usize, side: u16| {
        let entries: [Entry<'_>; 2] = [
            (b"iovl", (9, 4), &[], vec![2; n]),
            (b"av01", (side, side), &[], vec![]),
        ];
        OverlayImage::parse(&file(&entries, &[], &descriptor(false, &vec![(0, 0); n]))).map(|_| ())
    };
    assert!(parse(0, 10).is_err());
    assert_eq!(parse(MAX_OVERLAY_LAYERS, 10), Ok(()));
    assert_eq!(parse(MAX_OVERLAY_LAYERS + 1, 10), Err(ItemError::Limit));
    assert_eq!(parse(1, 12000), Err(ItemError::Limit));
    assert_eq!(parse(5, 11000), Err(ItemError::Limit));

    // Two placements of a 511-visit grid cross the aggregate item limit.
    let mut entries: Vec<Entry<'_>> = vec![(b"iovl", (9, 4), &[], vec![2])];
    for id in 2..=9 {
        entries.push((b"grid", (1 << (10 - id), 1), &[], vec![id + 1; 2]));
    }
    entries.push((b"av01", (1, 1), &[], vec![]));
    assert!(OverlayImage::parse(&file(&entries, &[], &descriptor(false, &[(0, 0)]))).is_ok());
    entries[0].3.push(2);
    assert_eq!(
        OverlayImage::parse(&file(&entries, &[], &descriptor(false, &[(0, 0); 2]))).unwrap_err(),
        ItemError::Limit
    );
}
