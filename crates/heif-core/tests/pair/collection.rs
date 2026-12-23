// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{compare_item, offset, picture, property_count, single};
use heif_core::{
    FileType, ImageIndex, ItemError, PrimaryItem, SingleImage, mux_alpha, mux_collection,
    mux_images,
};

#[test]
fn single_pair_and_collection_preserve_input_order_sampling_and_primary_brand() {
    for av1 in [false, true] {
        for chroma in [1, 3] {
            let first = single(av1, chroma, 192, 144);
            let mut second = single(av1, chroma, 130, 98);
            let mut third = single(av1, chroma, 129, 97);
            *second.last_mut().unwrap() ^= 1;
            *third.last_mut().unwrap() ^= 2;
            let files: [&[u8]; 3] = [&first, &second, &third];
            assert_eq!(mux_images(&files[..1], 1).unwrap(), first);
            for primary in [1, 2] {
                assert_eq!(
                    mux_images(&files[..2], primary).unwrap(),
                    mux_collection(&first, &second, primary).unwrap()
                );
            }
            // Only the third image loses the miaf brand for odd 4:2:0 HEIC.
            for primary in 1..=3 {
                let file = mux_images(&files, primary).unwrap();
                let index = ImageIndex::parse(&file).unwrap();
                assert_eq!(index.primary_id(), primary);
                assert!(index.top_level_images().map(|item| item.id).eq(1..=3));
                assert_eq!(index.references().count(), 0);
                let chosen = files[primary as usize - 1];
                assert_eq!(
                    FileType::parse(&file).unwrap(),
                    FileType::parse(chosen).unwrap()
                );
                assert_eq!(
                    index.primary().unwrap().data,
                    PrimaryItem::parse(chosen).unwrap().data
                );
                for (i, source) in files.iter().enumerate() {
                    compare_item(&index, i as u32 + 1, source);
                }
            }
        }
    }
}

#[test]
fn planar_images_keep_their_native_layout_and_primary_brands() {
    for av1 in [false, true] {
        for chroma in 0..=3 {
            for depth in [8, 10, 12] {
                let first = picture(av1, chroma, 192, 144, depth, true);
                let mut second = picture(av1, chroma, 129, 97, depth, true);
                *second.last_mut().unwrap() ^= 1;
                let files: [&[u8]; 3] = [&first, &second, &first];
                assert_eq!(mux_images(&files[..1], 1).unwrap(), first);
                assert!(mux_collection(&first, &second, 1).is_err());
                for inputs in [&files[..2], &files[..]] {
                    for primary in 1..=inputs.len() {
                        let output = mux_images(inputs, primary as u32).unwrap();
                        let index = ImageIndex::parse(&output).unwrap();
                        assert_eq!(index.primary_id() as usize, primary);
                        assert_eq!(index.top_level_images().count(), inputs.len());
                        assert_eq!(index.references().count(), 0);
                        assert_eq!(
                            FileType::parse(&output).unwrap(),
                            FileType::parse(inputs[primary - 1]).unwrap()
                        );
                        // Only the second ispe and, for HEIC, its clap are new.
                        assert_eq!(
                            property_count(&output),
                            property_count(&first) + 1 + usize::from(!av1)
                        );
                        for (i, input) in inputs.iter().enumerate() {
                            compare_item(&index, i as u32 + 1, input);
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn mix_planar_depth_sampling_and_rgb_profiles() {
    for av1 in [false, true] {
        let native = |chroma, depth| picture(av1, chroma, 64, 64, depth, true);
        for (a, b) in [
            (native(1, 8), native(1, 10)),
            (native(0, 10), native(0, 12)),
            (native(1, 12), native(2, 12)),
            (native(3, 10), native(0, 10)),
            (native(1, 8), single(av1, 1, 64, 64)),
            (native(3, 8), single(av1, 3, 64, 64)),
        ] {
            for files in [[&a, &a, &b], [&b, &a, &b]] {
                let files = files.map(Vec::as_slice);
                for (inputs, id) in [(&files[..2], 1), (&files[..2], 2), (&files[..], 3)] {
                    let file = mux_images(inputs, id).unwrap();
                    let index = ImageIndex::parse(&file).unwrap();
                    assert_eq!(
                        FileType::parse(&file).unwrap(),
                        FileType::parse(inputs[id as usize - 1]).unwrap()
                    );
                    for (i, original) in inputs.iter().enumerate() {
                        compare_item(&index, i as u32 + 1, original);
                    }
                }
            }
        }
    }
}

#[test]
fn property_limit_counts_distinct_records_not_associations() {
    // Shared av1C and pixi, one ispe per distinct width.
    let images: Vec<_> = (64..163).map(|w| single(true, 1, w, 64)).collect();
    let files: Vec<_> = images.iter().map(Vec::as_slice).collect();
    let file = mux_images(&files[..98], 98).unwrap();
    assert_eq!(property_count(&file), 100);
    compare_item(&ImageIndex::parse(&file).unwrap(), 98, files[97]);
    assert_eq!(mux_images(&files, 99), Err(ItemError::Limit));
}

#[test]
fn shared_properties_allow_a_thousand_items_with_full_width_ids() {
    let repeated = single(false, 1, 128, 96);
    let mut distinct = repeated.clone();
    *distinct.last_mut().unwrap() ^= 1;
    let mut primary = repeated.clone();
    *primary.last_mut().unwrap() ^= 2;
    let mut files = vec![repeated.as_slice(); 1000];
    files[255] = &distinct;
    files[999] = &primary;
    let file = mux_images(&files, 1000).unwrap();
    assert_eq!(property_count(&file), property_count(&repeated));
    let index = ImageIndex::parse(&file).unwrap();
    assert_eq!(index.primary_id(), 1000);
    assert!(index.top_level_images().map(|item| item.id).eq(1..=1000));
    for id in [1, 255, 256, 257, 999, 1000] {
        compare_item(&index, id, files[id as usize - 1]);
    }
    files.push(&repeated);
    assert_eq!(mux_images(&files, 1), Err(ItemError::Limit));
}

#[test]
fn output_limit_includes_the_collection_headers() {
    // Refer to one small input repeatedly. The packets alone fit by 456 bytes,
    // but a thousand item descriptions and extents exceed the 256 MiB limit.
    let image = SingleImage::Avif {
        config: [0x81, 0, 0x0c, 0],
        packet: &vec![1; (256 << 20) / 1000],
    }
    .mux(64, 64)
    .unwrap();
    assert!(matches!(
        mux_images(&[image.as_slice(); 1000], 1),
        Err(ItemError::Limit)
    ));
}

#[test]
fn reject_invalid_primary_mixed_codecs_and_noncanonical_properties() {
    let base = single(true, 1, 64, 64);
    assert!(mux_images(&[], 1).is_err());
    for id in [0, 4, u32::MAX] {
        assert!(mux_images(&[&base, &base, &base], id).is_err());
    }
    let spaced = SingleImage::Avif {
        config: [0x81, 0, 0x0c, 0],
        packet: &[1],
    }
    .with_pixel_aspect_ratio(4, 3)
    .mux(64, 64)
    .unwrap();
    // Keep every required property and change only the extra property's type.
    let mut unknown = spaced.clone();
    let pasp = offset(&unknown, b"pasp");
    unknown[pasp - 4..pasp].copy_from_slice(b"test");
    assert!(mux_images(&[&unknown], 1).is_err());
    for other in [
        single(false, 1, 64, 64),
        picture(false, 1, 64, 64, 10, true),
        mux_alpha(&base, &single(true, 0, 64, 64), false).unwrap(),
        unknown,
        spaced,
    ] {
        assert!(mux_images(&[&base, &base, &other], 1).is_err());
        assert!(mux_images(&[&other, &base, &base], 2).is_err());
    }
}
