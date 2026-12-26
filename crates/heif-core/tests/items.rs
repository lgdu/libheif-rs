// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_core::{Boxes, ItemError, PrimaryItem, SingleImage};
use std::borrow::Cow;

fn atom(kind: &[u8; 4], parts: &[&[u8]]) -> Vec<u8> {
    let len = parts.iter().map(|x| x.len()).sum::<usize>() + 8;
    let mut b = (len as u32).to_be_bytes().to_vec();
    b.extend(kind);
    for part in parts {
        b.extend_from_slice(part);
    }
    b
}

fn document(extents: &[(u32, u32)], extra: &[u8]) -> Vec<u8> {
    // Wide item ids, idat-relative offsets, a non-primary item and a wide ipma.
    let id = &70001u32.to_be_bytes();
    let info = atom(b"infe", &[b"\x03\0\0\0", id, b"\0\0av01\0"]);
    let other = atom(b"infe", &[b"\x02\0\0\0\0\x03\0\0mime\0text/plain\0"]);
    let iinf = atom(b"iinf", &[b"\0\0\0\0\0\x02", &other, &info]);
    let pitm = atom(b"pitm", &[b"\x01\0\0\0", id]);
    let ispe = atom(
        b"ispe",
        &[&[0; 4], &321u32.to_be_bytes(), &241u32.to_be_bytes()],
    );
    let av1c = atom(b"av1C", &[b"\x81\0\x0c\0"]);
    let colr = atom(b"colr", &[b"nclx\0\x01\0\x0d\0\x06\x80"]);
    let ipco = atom(b"ipco", &[&ispe, &av1c, &colr, &atom(b"free", &[])]);
    let ipma = atom(
        b"ipma",
        &[b"\x01\0\0\x01\0\0\0\x01", id, b"\x03\x80\x02\0\x01\0\x03"],
    );
    let mut pairs = Vec::new();
    for (offset, len) in extents {
        pairs.extend(offset.to_be_bytes());
        pairs.extend(len.to_be_bytes());
    }
    let iloc = atom(
        b"iloc",
        &[
            b"\x02\0\0\0\x44\0\0\0\0\x01",
            id,
            b"\0\x01\0\0",
            &(extents.len() as u16).to_be_bytes(),
            &pairs,
        ],
    );
    let meta = atom(
        b"meta",
        &[
            &[0; 4],
            &atom(b"hdlr", &[&[0; 8], b"pict", &[0; 13]]),
            &iloc,
            &iinf,
            &pitm,
            &atom(b"iprp", &[&ipco, &ipma]),
            &atom(b"idat", &[b"abcd1234"]),
            extra,
        ],
    );
    [atom(b"ftyp", &[b"avif\0\0\0\0avif"]), meta].concat()
}

fn offset(data: &[u8], tag: &[u8; 4]) -> usize {
    data.windows(4).position(|s| s == tag).unwrap() + 4
}

#[test]
fn short_extended_and_terminal_boxes() {
    let data = [
        atom(b"free", &[]),
        b"\0\0\0\x01uuid\0\0\0\0\0\0\0\x20".to_vec(),
        vec![1; 16],
        b"\0\0\0\0mdatxyz".to_vec(),
    ]
    .concat();
    let boxes = Boxes::new(&data).collect::<Result<Vec<_>, _>>().unwrap();
    assert_eq!(boxes.len(), 3);
    assert_eq!(boxes[1].payload_offset, 24);
    assert_eq!(boxes[2].payload, b"xyz");
    for bad in [
        b"\0\0\0\x07mdat".as_slice(),
        b"\0\0\0\x01mdat",
        b"\0\0\0\x10mdatabc",
    ] {
        let mut it = Boxes::new(bad);
        assert!(it.next().unwrap().is_err());
        assert!(it.next().is_none());
    }
}

#[test]
fn resolve_associated_properties_and_borrow_adjacent_extents() {
    let data = document(&[(0, 4), (4, 4)], &[]);
    let p = PrimaryItem::parse(&data).unwrap();
    assert_eq!(
        (p.id, p.kind, p.width, p.height),
        (70001, *b"av01", 321, 241)
    );
    assert_eq!(p.av1_config.unwrap(), b"\x81\0\x0c\0");
    assert_eq!(p.color.unwrap().matrix, 6);
    assert_eq!(p.data.as_ref(), b"abcd1234");
    assert!(matches!(p.data, Cow::Borrowed(_)));
    for length in 0..data.len() {
        assert!(PrimaryItem::parse(&data[..length]).is_err());
    }
}

#[test]
fn concatenate_only_disjoint_ranges_and_detect_auxiliary() {
    let aux = atom(
        b"iref",
        &[
            b"\x01\0\0\0",
            &atom(
                b"auxl",
                &[&3u32.to_be_bytes(), b"\0\x01", &70001u32.to_be_bytes()],
            ),
        ],
    );
    let data = document(&[(5, 2), (0, 3)], &aux);
    let p = PrimaryItem::parse(&data).unwrap();
    assert!(p.has_auxiliary);
    assert!(matches!(p.data, Cow::Owned(_)));
    assert_eq!(p.data.as_ref(), b"23abc");
}

#[test]
fn reject_bad_indices_unknown_essential_properties_and_excess_extents() {
    for index in [0, 1, 4, 5] {
        let mut data = document(&[(0, 8)], &[]);
        let pos = offset(&data, b"ipma") + 14;
        data[pos] = index;
        assert!(PrimaryItem::parse(&data).is_err());
    }
    assert!(PrimaryItem::parse(&document(&[(7, 2)], &[])).is_err());
    assert!(matches!(
        PrimaryItem::parse(&document(&[(0, 2); 33], &[])),
        Err(ItemError::Limit)
    ));
    let mut data = document(&[(0, 8)], &[]);
    let pos = offset(&data, b"iloc") + 17;
    data[pos] = 1;
    assert!(matches!(
        PrimaryItem::parse(&data),
        Err(ItemError::Unsupported(_))
    ));
}

#[test]
fn file_offsets_must_point_inside_media_data() {
    let mut data = document(&[(0, 4)], &[]);
    let pos = offset(&data, b"iloc");
    data[pos + 15] = 0;
    data.extend(atom(b"mdat", &[b"OBUs"]));
    assert!(PrimaryItem::parse(&data).is_err());
    let start = offset(&data, b"mdat") as u32;
    data[pos + 20..pos + 24].copy_from_slice(&start.to_be_bytes());
    assert_eq!(PrimaryItem::parse(&data).unwrap().data.as_ref(), b"OBUs");
}

#[test]
fn planar_pixi_tracks_depth_and_channel_count() {
    let item = || heif_core::SingleImage::Avif {
        config: [0x81, 0x40, 0x6c, 0],
        packet: &[1],
    };
    for chroma in 0..=3 {
        let file = item().mux_planar(17, 19, 12, chroma).unwrap();
        let primary = PrimaryItem::parse(&file).unwrap();
        let channels = if chroma == 0 { 1 } else { 3 };
        assert_eq!(primary.pixel_depths.unwrap(), &[12; 3][..channels]);
        assert_eq!(primary.color.unwrap().matrix, 6);
    }
    for depth in [0, 9, 11, 13, 16] {
        assert!(item().mux_planar(1, 1, depth, 1).is_err());
    }
    assert!(item().mux_planar(1, 1, 12, 4).is_err());
    assert!(item().mux_with_color(1, 1, 12, 0).is_err());
}

fn avif() -> SingleImage<'static> {
    SingleImage::Avif {
        config: [0x81, 0, 0x0c, 0],
        packet: &[1, 2, 3],
    }
}

#[test]
fn square_pixel_spacing_is_implicit_but_explicit_input_is_preserved() {
    let original = avif().mux(65, 63).unwrap();
    let item = PrimaryItem::parse(&original).unwrap();
    assert_eq!(item.pixel_aspect_ratio, None);
    assert_eq!(item.pixel_aspect_ratio_or_default(), (1, 1));
    for n in [1, 2, 0, u32::MAX] {
        let square = avif().with_pixel_aspect_ratio(n, n).mux(65, 63).unwrap();
        assert_eq!(square, original);
    }
    let mut file = avif().with_pixel_aspect_ratio(2, 3).mux(65, 63).unwrap();
    let pasp = offset(&file, b"pasp");
    file[pasp + 4..pasp + 8].copy_from_slice(&2u32.to_be_bytes());
    let item = PrimaryItem::parse(&file).unwrap();
    assert_eq!(item.pixel_aspect_ratio, Some((2, 2)));
    assert_eq!(item.pixel_aspect_ratio_or_default(), (2, 2));
}

#[test]
fn pixel_spacing_keeps_raw_unsigned_fields_and_does_not_transform_pixels() {
    let original = avif().mux(65, 63).unwrap();
    for (h, v) in [(4, 3), (16, 12), (0, 2), (2, 0), (u32::MAX, 7)] {
        let file = avif().with_pixel_aspect_ratio(h, v).mux(65, 63).unwrap();
        let item = PrimaryItem::parse(&file).unwrap();
        assert_eq!(item.pixel_aspect_ratio, Some((h, v)));
        assert_eq!(item.pixel_aspect_ratio_or_default(), (h, v));
        assert_eq!((item.width, item.height), (65, 63));
        assert!(!item.has_transform);
        assert_eq!(item.data.as_ref(), [1, 2, 3]);
        let pasp = offset(&file, b"pasp");
        assert_eq!(&file[pasp..pasp + 4], &h.to_be_bytes());
        assert_eq!(&file[pasp + 4..pasp + 8], &v.to_be_bytes());
        let ipma = offset(&file, b"ipma");
        assert_eq!(&file[ipma + 10..ipma + 15], &[4, 0x81, 2, 3, 4]);
        assert_eq!(file.len(), original.len() + 17);
        assert_eq!(offset(&file, b"mdat"), offset(&original, b"mdat") + 17);
    }
}

#[test]
fn pixel_spacing_follows_pixi_and_precedes_crop_in_the_association_list() {
    // libheif 1.23.7, 65x63 YUV420 cropped from 66x64, explicit colr.
    let heic = || SingleImage::Heic {
        config: [0; 23],
        parameters: [&[0x40, 1], &[0x42, 1], &[0x44, 1]],
        nals: &[&[0x28, 1, 0x80]],
        padded_size: (66, 64),
    };
    let original = heic().mux_planar(65, 63, 8, 1).unwrap();
    let writer = || heic().with_pixel_aspect_ratio(4, 3);
    let file = writer().mux_planar(65, 63, 8, 1).unwrap();
    assert_eq!(writer().mux_with_color(65, 63, 8, 6).unwrap(), file);
    let item = PrimaryItem::parse(&file).unwrap();
    assert_eq!(item.pixel_aspect_ratio, Some((4, 3)));
    assert!(item.clean_aperture.is_some());
    assert_eq!(item.data.as_ref(), [0, 0, 0, 3, 0x28, 1, 0x80]);
    let props = [b"hvcC", b"colr", b"ispe", b"clap", b"pixi", b"pasp"];
    assert!(props.map(|tag| offset(&file, tag)).is_sorted());
    let ipma = offset(&file, b"ipma");
    assert_eq!(&file[ipma + 10..ipma + 17], &[6, 0x81, 2, 3, 5, 6, 0x84]);
    let base = offset(&file, b"iloc") + 12;
    let mdat = offset(&file, b"mdat");
    assert_eq!(mdat, offset(&original, b"mdat") + 17);
    assert_eq!(&file[base..base + 4], &(mdat as u32).to_be_bytes());
}

#[test]
fn pixel_spacing_requires_a_valid_associated_property() {
    let mut file = avif().with_pixel_aspect_ratio(4, 3).mux(65, 63).unwrap();
    let index = offset(&file, b"ipma") + 14;
    file[index] = 0;
    assert_eq!(PrimaryItem::parse(&file).unwrap().pixel_aspect_ratio, None);
    file[index] = 0x84;
    assert_eq!(
        PrimaryItem::parse(&file).unwrap().pixel_aspect_ratio,
        Some((4, 3))
    );
    let pixi = offset(&file, b"pixi");
    file[pixi - 4..pixi].copy_from_slice(b"pasp");
    assert_eq!(
        PrimaryItem::parse(&file).unwrap_err(),
        ItemError::Invalid("duplicate pasp")
    );
    // A repeated non-essential value is emitted by libheif handle setters.
    file[index] = 4;
    file[pixi..pixi + 8].copy_from_slice(&[0, 0, 0, 16, 0, 0, 0, 9]);
    let first = PrimaryItem::parse(&file).unwrap().pixel_aspect_ratio;
    assert_eq!(first, Some((16, 9)));
    for (tag, expected) in [
        (b"av1C", ItemError::Truncated),
        (b"colr", ItemError::Invalid("trailing fields")),
    ] {
        let mut file = document(&[(0, 4)], &[]);
        let pos = offset(&file, tag);
        file[pos - 4..pos].copy_from_slice(b"pasp");
        assert_eq!(PrimaryItem::parse(&file).unwrap_err(), expected);
    }
}

#[path = "items/index.rs"]
mod index;

#[path = "items/grid.rs"]
mod grid;

#[path = "items/derived.rs"]
mod derived;

#[path = "items/overlay.rs"]
mod overlay;

#[path = "items/gain.rs"]
mod gain;

#[path = "items/iso.rs"]
mod iso;

#[path = "items/embedded.rs"]
mod embedded;

#[path = "items/hdr.rs"]
mod hdr;

#[test]
fn av1_pyramid_reference_requires_a_matching_group_and_coded_base() {
    let id = 70_001u32.to_be_bytes();
    let base = 3u32.to_be_bytes();
    let reference = atom(b"base", &[&id, &[0, 1], &base]);
    let iref = atom(b"iref", &[&[1, 0, 0, 0], &reference]);
    let file = |members: &[u8], coded: bool| {
        let pymd = atom(
            b"pymd",
            &[
                &[0; 4],
                &1u32.to_be_bytes(),
                &2u32.to_be_bytes(),
                members,
                &[0, 64, 0, 64],
                &[0, 2, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0],
            ],
        );
        let mut data = document(&[(0, 4)], &[iref.clone(), atom(b"grpl", &[&pymd])].concat());
        if coded {
            let pos = offset(&data, b"mime") - 4;
            data[pos..pos + 4].copy_from_slice(b"av01");
        }
        data
    };
    let group = [id, base].concat();
    assert_eq!(
        PrimaryItem::parse(&file(&group, true))
            .unwrap()
            .data
            .as_ref(),
        b"abcd"
    );
    assert!(PrimaryItem::parse(&document(&[(0, 4)], &iref)).is_err());
    assert!(PrimaryItem::parse(&file(&group, false)).is_err());
    assert!(PrimaryItem::parse(&file(&[base, id].concat(), true)).is_err());
    assert!(PrimaryItem::parse(&file(&[base, base].concat(), true)).is_err());
    assert!(PrimaryItem::parse(&file(&group[..7], true)).is_err());
}
