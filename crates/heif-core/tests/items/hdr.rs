// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{atom, document, offset};
use heif_core::{
    ContentLightLevel, HdrMetadata, ImageIndex, ItemError, MasteringDisplayColourVolume,
};

fn properties(boxes: &[Vec<u8>], links: &[(u8, &[u8])]) -> Vec<u8> {
    // No image data or locations. Metadata queries must never need these.
    let mut items = vec![0; 4];
    items.extend(6u16.to_be_bytes());
    for (id, kind) in [
        (1, b"grid"),
        (2, b"tmap"),
        (3, b"hvc1"),
        (4, b"av01"),
        (5, b"Exif"),
        (6, b"hvc1"),
    ] {
        items.extend(atom(
            b"infe",
            &[
                &[2, 0, 0, u8::from(id != 1), 0, id, 0, u8::from(id == 6)],
                kind,
                &[0],
            ],
        ));
    }
    let mut ipma = vec![0; 4];
    ipma.extend((links.len() as u32).to_be_bytes());
    for &(id, fields) in links {
        ipma.extend([0, id, fields.len() as u8]);
        ipma.extend(fields);
    }
    let props = atom(
        b"iprp",
        &[&atom(b"ipco", &[&boxes.concat()]), &atom(b"ipma", &[&ipma])],
    );
    let meta = atom(
        b"meta",
        &[
            &[0; 4],
            &atom(b"hdlr", &[&[0; 8], b"pict", &[0; 13]]),
            &atom(b"iinf", &[&items]),
            &atom(b"pitm", &[&[0, 0, 0, 0, 0, 1]]),
            &props,
        ],
    );
    [atom(b"ftyp", &[b"mif1\0\0\0\0heic"]), meta].concat()
}

#[test]
fn static_hdr_is_scoped_to_the_requested_item() {
    let mut encoded = Vec::new();
    for n in [13250u16, 34500, 7500, 3000, 34000, 16000, 15635, 16450] {
        encoded.extend(n.to_be_bytes());
    }
    encoded.extend(10_000_000u32.to_be_bytes());
    encoded.extend(50u32.to_be_bytes());
    let file = properties(
        &[
            atom(b"clli", &[&[3, 232, 1, 144]]),
            atom(b"mdcv", &[&encoded]),
            atom(b"clli", &[&[0; 4]]),
        ],
        &[(1, &[1]), (2, &[0x82, 0, 0x81]), (3, &[3])],
    );
    let idx = ImageIndex::parse(&file).unwrap();
    let clli = Some(ContentLightLevel {
        max_content_light_level: 1000,
        max_pic_average_light_level: 400,
    });
    let primary = idx.hdr_metadata(idx.primary_id()).unwrap();
    assert_eq!(primary.content_light_level, clli);
    assert_eq!(primary.mastering_display_colour_volume, None);
    let tone = idx.hdr_metadata(2).unwrap();
    assert_eq!(tone.content_light_level, clli);
    let raw = tone.mastering_display_colour_volume.unwrap();
    assert_eq!(
        raw,
        MasteringDisplayColourVolume {
            display_primaries_x: [13250, 7500, 34000],
            display_primaries_y: [34500, 3000, 16000],
            white_point_x: 15635,
            white_point_y: 16450,
            max_display_mastering_luminance: 10_000_000,
            min_display_mastering_luminance: 50,
        }
    );
    let display = raw.decode();
    assert_eq!(display.display_primaries_x, [0.265, 0.15, 0.68]);
    assert_eq!(display.display_primaries_y, [0.69, 0.06, 0.32]);
    assert_eq!(
        (display.white_point_x, display.white_point_y),
        (0.3127, 0.329)
    );
    assert_eq!(display.max_display_mastering_luminance, 1000.);
    assert_eq!(display.min_display_mastering_luminance, 0.005);
    assert_eq!(
        idx.hdr_metadata(3).unwrap().content_light_level,
        Some(ContentLightLevel {
            max_content_light_level: 0,
            max_pic_average_light_level: 0
        })
    );
    assert_eq!(idx.hdr_metadata(4).unwrap(), HdrMetadata::default());
    for id in [5, 6, 7] {
        assert!(idx.hdr_metadata(id).is_err());
    }
}

#[test]
fn static_hdr_wide_ids_and_essential_associations() {
    let mut file = document(&[(0, 4)], &[]);
    let off = offset(&file, b"av1C");
    file[off - 4..off].copy_from_slice(b"clli");
    file[off..off + 4].copy_from_slice(&[255, 254, 128, 1]);
    let index = ImageIndex::parse(&file).unwrap();
    let level = index
        .hdr_metadata(70001)
        .unwrap()
        .content_light_level
        .unwrap();
    assert_eq!(level.max_content_light_level, 65534);
    assert_eq!(level.max_pic_average_light_level, 32769);
    assert_eq!(index.resolve(70001).unwrap().data.as_ref(), b"abcd");
}

#[test]
fn static_hdr_rejects_bad_lengths_duplicate_or_invalid_associations() {
    for (kind, n) in [(b"clli", 4), (b"mdcv", 24)] {
        for len in (0..n).chain([n + 1]) {
            let file = properties(&[atom(kind, &[&vec![0; len]])], &[(2, &[1])]);
            let index = ImageIndex::parse(&file).unwrap();
            assert_eq!(
                index.hdr_metadata(2),
                Err(ItemError::Invalid("HDR display metadata"))
            );
            assert_eq!(index.hdr_metadata(1).unwrap(), HdrMetadata::default());
        }
        let prop = atom(kind, &[&vec![0; n]]);
        for a in [&[1, 1][..], &[1, 2], &[0x80], &[3]] {
            let file = properties(&[prop.clone(), prop.clone()], &[(1, a)]);
            assert!(ImageIndex::parse(&file).unwrap().hdr_metadata(1).is_err());
        }
        let file = properties(&[prop], &[(1, &[1]), (1, &[0])]);
        assert!(ImageIndex::parse(&file).unwrap().hdr_metadata(1).is_err());
    }
}

#[test]
fn pixel_decode_tolerates_only_well_formed_optional_display_repetitions() {
    let mut file = document(&[(0, 4)], &[]);
    let light = offset(&file, b"av1C");
    file[light - 4..light].copy_from_slice(b"clli");
    let fields = offset(&file, b"ipma") + 13;
    // A second optional property with the wrong length must still fail.
    file[fields] = 0;
    let other = offset(&file, b"colr");
    file[other - 4..other].copy_from_slice(b"clli");
    assert!(matches!(
        ImageIndex::parse(&file).unwrap().resolve(70001),
        Err(ItemError::Invalid("HDR display metadata"))
    ));
    // Replace colr and the following free box without shifting later boxes.
    let second = atom(b"clli", &[&[0; 4]]);
    let padding = atom(b"free", &[&[0; 7]]);
    file[other - 8..other + 19].copy_from_slice(&[second, padding].concat());
    for (first, last) in [(0, 0), (0x80, 0), (0, 0x80)] {
        file[fields..fields + 6].copy_from_slice(&[first, 2, 0, 1, last, 3]);
        let index = ImageIndex::parse(&file).unwrap();
        assert_eq!(index.resolve(70001).is_ok(), first == 0 && last == 0);
        assert!(index.hdr_metadata(70001).is_err());
    }
}

#[test]
fn mastering_display_decodes_unknown_fields_independently_like_libheif() {
    for (max, min, expected) in [
        (49_999, 0, (0., 0.)),
        (50_000, 1, (5., 0.0001)),
        (50_000, 50_000, (5., 5.)),
        (100_000_000, 50_000, (10_000., 5.)),
        (100_000_001, 50_001, (0., 0.)),
        (u32::MAX, 1, (0., 0.0001)),
    ] {
        let decoded = MasteringDisplayColourVolume {
            display_primaries_x: [4, 5, 37_000],
            display_primaries_y: [42_000, 4, 5],
            white_point_x: 37_001,
            white_point_y: 42_001,
            max_display_mastering_luminance: max,
            min_display_mastering_luminance: min,
        }
        .decode();
        assert_eq!(decoded.display_primaries_x, [0., 0.0001, 0.74]);
        assert_eq!(decoded.display_primaries_y, [0.84, 0., 0.0001]);
        assert_eq!((decoded.white_point_x, decoded.white_point_y), (0., 0.));
        assert_eq!(
            (
                decoded.max_display_mastering_luminance,
                decoded.min_display_mastering_luminance
            ),
            expected
        );
    }
}
