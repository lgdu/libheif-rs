// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_core::{
    Boxes, FileType, ImageIndex, PrimaryItem, SingleImage, mux_alpha, mux_collection, mux_thumbnail,
};

fn single(av1: bool, chroma: u8, width: u32, height: u32) -> Vec<u8> {
    // Minimal configuration records and distinct opaque payloads. Muxing
    // checks container structure and does not need a decoder.
    let packet = [0x28, 1, 0x80 | chroma];
    let nals = [packet.as_slice()];
    let image = if av1 {
        let config = match chroma {
            0 => [0x81, 0, 0x1c, 0],
            1 => [0x81, 0, 0x0c, 0],
            _ => [0x81, 0x20, 0x02, 0],
        };
        SingleImage::Avif {
            config,
            packet: &packet,
        }
    } else {
        let mut config = [0; 23];
        config[0] = 1;
        config[16..19].copy_from_slice(&[0xfc | chroma, 0xf8, 0xf8]);
        config[21..23].copy_from_slice(&[15, 3]);
        SingleImage::Heic {
            config,
            parameters: [&[0x40, 1, 2], &[0x42, 1, 3], &[0x44, 1, 4]],
            nals: &nals,
            padded_size: (width.next_multiple_of(2), height.next_multiple_of(2)),
        }
    };
    match chroma {
        0 => image.mux_planar(width, height, 8, 0),
        1 => image.mux(width, height),
        _ => image.mux_with_color(width, height, 8, 0),
    }
    .unwrap()
}

fn offset(file: &[u8], tag: &[u8; 4]) -> usize {
    file.windows(4).position(|window| window == tag).unwrap() + 4
}

#[test]
fn alpha_pair_preserves_payloads_profiles_and_shared_geometry() {
    for av1 in [false, true] {
        for chroma in [1, 3] {
            for (w, h) in [(64, 64), (129, 97)] {
                let color_file = single(av1, chroma, w, h);
                let alpha_file = single(av1, 0, w, h);
                let original = PrimaryItem::parse(&color_file).unwrap();
                let plane = PrimaryItem::parse(&alpha_file).unwrap();
                for premultiplied in [false, true] {
                    let pair = mux_alpha(&color_file, &alpha_file, premultiplied).unwrap();
                    let index = ImageIndex::parse(&pair).unwrap();
                    let color = index.primary().unwrap();
                    let alpha = index.resolve(2).unwrap();
                    assert_eq!(index.primary_id(), 1);
                    assert!(index.top_level_images().map(|i| i.id).eq([1]));
                    assert!(index.auxiliary_images(1).eq([2]));
                    assert_eq!(index.references().count(), 1 + usize::from(premultiplied));
                    assert_eq!(
                        index
                            .references()
                            .any(|r| r.kind == *b"prem" && r.from == 1 && r.to == 2),
                        premultiplied
                    );
                    assert!(color.has_auxiliary);
                    assert!(!alpha.has_auxiliary);
                    assert_eq!(color.data, original.data);
                    assert_eq!(alpha.data, plane.data);
                    assert_eq!(color.color, original.color);
                    assert_eq!(alpha.color, None);
                    assert_eq!(color.pixel_depths.unwrap(), &[8; 3]);
                    assert_eq!(alpha.pixel_depths.unwrap(), &[8]);
                    assert_eq!(alpha.clean_aperture, original.clean_aperture);
                    assert_eq!(color.clean_aperture, original.clean_aperture);
                    assert_eq!(alpha.av1_config, plane.av1_config);
                    assert_eq!(alpha.hevc_config, plane.hevc_config);
                    let urn: &[u8] = if av1 {
                        b"urn:mpeg:mpegB:cicp:systems:auxiliary:alpha"
                    } else {
                        b"urn:mpeg:hevc:2015:auxid:1"
                    };
                    assert_eq!(alpha.auxiliary_type, Some(urn));
                    assert_eq!(color.auxiliary_type, None);
                    assert_eq!(
                        FileType::parse(&pair).unwrap(),
                        FileType::parse(&color_file).unwrap()
                    );
                    let data = Boxes::new(&pair).last().unwrap().unwrap().payload;
                    assert_eq!(
                        data.split_at(color.data.len()),
                        (color.data.as_ref(), alpha.data.as_ref())
                    );
                }
            }
        }
    }
}

#[test]
fn match_libheif_property_and_reference_order() {
    // libheif 1.23.7, 129x97. HEIC uses one shared essential clap
    // positioned before both pixi boxes but associated last.
    for (av1, chroma, expected) in [
        (
            true,
            1,
            &[0, 1, 3, 0x81, 2, 3, 0, 2, 4, 0x84, 2, 5, 0x86][..],
        ),
        (
            true,
            3,
            &[0, 1, 4, 0x81, 2, 3, 4, 0, 2, 4, 0x85, 3, 6, 0x87],
        ),
        (
            false,
            1,
            &[0, 1, 4, 0x81, 2, 4, 0x83, 0, 2, 5, 0x85, 2, 6, 0x87, 0x83],
        ),
        (
            false,
            3,
            &[
                0, 1, 5, 0x81, 2, 3, 5, 0x84, 0, 2, 5, 0x86, 3, 7, 0x88, 0x84,
            ],
        ),
    ] {
        let color = single(av1, chroma, 129, 97);
        let alpha = single(av1, 0, 129, 97);
        let file = mux_alpha(&color, &alpha, true).unwrap();
        let ipma = offset(&file, b"ipma");
        let iref = offset(&file, b"iref");
        assert_eq!(&file[ipma + 8..iref - 8], expected);
        assert_eq!(
            &file[iref + 4..offset(&file, b"mdat") - 8],
            b"\0\0\0\x0eauxl\0\x02\0\x01\0\x01\0\0\0\x0eprem\0\x01\0\x01\0\x02"
        );
    }
}

#[test]
fn reject_mismatched_or_noncanonical_single_images() {
    let color = single(false, 1, 129, 97);
    let alpha = single(false, 0, 129, 97);
    let paired = mux_alpha(&color, &alpha, false).unwrap();
    for invalid in [
        single(true, 0, 129, 97),
        single(false, 0, 130, 98),
        single(false, 0, 128, 97),
        color.clone(),
        paired.clone(),
    ] {
        assert!(mux_alpha(&color, &invalid, false).is_err());
    }
    assert!(mux_alpha(&paired, &alpha, false).is_err());
    assert!(mux_alpha(&alpha, &color, false).is_err());
    for n in 0..alpha.len() {
        assert!(mux_alpha(&color, &alpha[..n], false).is_err());
    }
    for (field, n) in [
        (b"ftyp", 0),
        (b"iloc", 15),
        (b"infe", 3),
        (b"infe", 7),
        (b"ipma", 11),
        (b"hvcC", 16),
        (b"hvcC", 17),
        (b"hvcC", 26),
        (b"colr", 10),
        (b"clap", 19),
        (b"pixi", 5),
    ] {
        let mut invalid = alpha.clone();
        let at = offset(&invalid, field) + n;
        invalid[at] ^= 1;
        assert!(mux_alpha(&color, &invalid, false).is_err());
    }
    let mut extra = alpha.clone();
    extra.extend_from_slice(b"\0\0\0\x08free");
    assert!(mux_alpha(&color, &extra, false).is_err());
    let spaced = SingleImage::Avif {
        config: [0x81, 0, 0x0c, 0],
        packet: &[1],
    }
    .with_pixel_aspect_ratio(4, 3)
    .mux(129, 97)
    .unwrap();
    let alpha = single(true, 0, 129, 97);
    assert!(mux_alpha(&spaced, &alpha, false).is_err());
}

fn property_count(file: &[u8]) -> usize {
    let start = offset(file, b"ipco");
    let size = u32::from_be_bytes(file[start - 8..start - 4].try_into().unwrap()) as usize;
    Boxes::new(&file[start..start + size - 8])
        .map(Result::unwrap)
        .count()
}

fn compare_item(index: &ImageIndex<'_>, id: u32, single: &[u8]) {
    let got = index.resolve(id).unwrap();
    let expected = PrimaryItem::parse(single).unwrap();
    assert_eq!((got.width, got.height), (expected.width, expected.height));
    assert_eq!(got.clean_aperture, expected.clean_aperture);
    assert_eq!(got.color, expected.color);
    assert_eq!(got.pixel_depths, expected.pixel_depths);
    assert_eq!(got.av1_config, expected.av1_config);
    assert_eq!(got.hevc_config, expected.hevc_config);
    assert_eq!(got.data, expected.data);
    assert!(!got.has_auxiliary);
}

#[test]
fn collection_keeps_both_images_and_uses_selected_primary_brands() {
    for av1 in [false, true] {
        for chroma in [1, 3] {
            let first = single(av1, chroma, 192, 144);
            let mut second = single(av1, chroma, 129, 97);
            *second.last_mut().unwrap() ^= 1;
            for primary in [1, 2] {
                let pair = mux_collection(&first, &second, primary).unwrap();
                let index = ImageIndex::parse(&pair).unwrap();
                assert_eq!(index.primary_id(), primary);
                assert!(index.top_level_images().map(|item| item.id).eq([1, 2]));
                assert_eq!(index.references().count(), 0);
                assert!(!pair.windows(4).any(|w| w == b"iref"));
                let chosen = if primary == 1 { &first } else { &second };
                assert_eq!(
                    FileType::parse(&pair).unwrap(),
                    FileType::parse(chosen).unwrap()
                );
                assert_eq!(
                    PrimaryItem::parse(&pair).unwrap().data,
                    PrimaryItem::parse(chosen).unwrap().data
                );
                compare_item(&index, 1, &first);
                compare_item(&index, 2, &second);
                // Equal records are shared. Here only ispe and (HEVC) clap are new.
                assert_eq!(
                    property_count(&pair),
                    property_count(&first) + 1 + usize::from(!av1)
                );
            }
            let same = mux_collection(&second, &second, 2).unwrap();
            assert_eq!(property_count(&same), property_count(&second));
        }
    }
}

#[test]
fn thumbnail_reuses_properties_and_points_from_child_to_master() {
    for av1 in [false, true] {
        let first = single(av1, 1, 192, 144);
        let mut second = single(av1, 1, 96, 72);
        if !av1 {
            // Two distinct hvcC records, as for the libheif 1.23.7 fixture.
            let parameter = offset(&second, b"hvcC") + 23 + 5 + 2;
            second[parameter] ^= 1;
        }
        let file = mux_thumbnail(&first, &second).unwrap();
        let index = ImageIndex::parse(&file).unwrap();
        assert_eq!(index.primary_id(), 1);
        assert!(index.top_level_images().map(|i| i.id).eq([1]));
        assert!(index.thumbnails(1).eq([2]));
        assert_eq!(index.references().count(), 1);
        compare_item(&index, 1, &first);
        compare_item(&index, 2, &second);
        let expected = if av1 { [0x81, 4, 3] } else { [0x84, 5, 3] };
        let end = offset(&file, b"iref") - 8;
        assert_eq!(&file[end - 3..end], expected);
    }
    let master = single(false, 3, 130, 98);
    let thumb = single(false, 3, 129, 97);
    // Both ispe boxes say 130x98. Only the thumbnail specifies a crop.
    let file = mux_thumbnail(&master, &thumb).unwrap();
    let index = ImageIndex::parse(&file).unwrap();
    compare_item(&index, 1, &master);
    compare_item(&index, 2, &thumb);
    assert_eq!(property_count(&file), property_count(&master) + 1);
}

#[test]
fn reject_unsupported_layouts_and_invalid_primary_or_thumbnail() {
    let master = single(true, 1, 64, 64);
    let thumb = single(true, 1, 32, 32);
    for id in [0, 3, u32::MAX] {
        assert!(mux_collection(&master, &thumb, id).is_err());
    }
    for incompatible in [
        single(false, 1, 32, 32),
        single(true, 3, 32, 32),
        single(true, 0, 32, 32),
        mux_thumbnail(&thumb, &single(true, 1, 16, 16)).unwrap(),
    ] {
        assert!(mux_collection(&master, &incompatible, 1).is_err());
        assert!(mux_thumbnail(&master, &incompatible).is_err());
    }
    for (w, h) in [(64, 64), (64, 32), (32, 64), (31, 65)] {
        assert!(mux_thumbnail(&master, &single(true, 1, w, h)).is_err());
    }
}
