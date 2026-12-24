// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{picture, property_count, single};
use GridTransform::{CleanAperture, Crop, Mirror, Rotate};
use heif_core::{
    FileType, GridTransform, ImageIndex, ItemError, Orientation, PrimaryItem, SingleImage,
    grid_crop, mux_alpha, mux_image_with_transforms,
};

#[test]
fn exif_orientations_reuse_coded_images_with_independent_alpha() {
    use Orientation::{Mirror as M, Rotate as R};
    let orientations: &[&[Orientation]] = &[
        &[],
        &[M(1)],
        &[R(2)],
        &[M(0)],
        &[R(3), M(1)],
        &[R(3)],
        &[R(3), M(0)],
        &[R(1)],
    ];
    for av1 in [false, true] {
        for chroma in 0..=3 {
            for (depth, mask_depth) in [(8, 10), (10, 12), (12, 8)] {
                let main = picture(av1, chroma, 95, 63, depth, true);
                let mask = picture(av1, 0, 95, 63, mask_depth, true);
                let opaque = PrimaryItem::parse(&main).unwrap();
                let plain = mux_alpha(&main, &mask, false).unwrap();
                for (orientation, &expected) in (1..).zip(orientations) {
                    let ops = GridTransform::from_exif_orientation(orientation).unwrap();
                    let file = mux_image_with_transforms(&main, None, false, ops).unwrap();
                    if orientation == 1 {
                        assert_eq!(file, main);
                    }
                    let index = ImageIndex::parse(&file).unwrap();
                    assert_eq!(index.coded_orientation(1).unwrap(), expected);
                    super::compare_item(&index, 1, &main);
                    for prem in [false, true] {
                        let paired =
                            mux_image_with_transforms(&main, Some(&mask), prem, ops).unwrap();
                        if orientation == 1 {
                            assert_eq!(paired, mux_alpha(&main, &mask, prem).unwrap());
                        }
                        // Both planes share the same transformative properties.
                        assert_eq!(
                            property_count(&paired),
                            property_count(&plain) + expected.len()
                        );
                        assert_eq!(
                            FileType::parse(&paired).unwrap(),
                            FileType::parse(&main).unwrap()
                        );
                        let index = ImageIndex::parse(&paired).unwrap();
                        assert_eq!(index.primary_id(), 1);
                        assert_eq!(index.alpha_image_id(1).unwrap(), Some(2));
                        assert_eq!(
                            index
                                .references()
                                .any(|r| r.kind == *b"prem" && r.from == 1 && r.to == 2),
                            prem
                        );
                        assert_eq!(index.primary().unwrap().color, opaque.color);
                        assert_eq!(index.resolve(2).unwrap().color, None);
                        for (id, src) in [(1, &main), (2, &mask)] {
                            let item = index.resolve(id).unwrap();
                            let original = PrimaryItem::parse(src).unwrap();
                            assert_eq!(index.coded_orientation(id).unwrap(), expected);
                            assert_eq!(item.clean_aperture, original.clean_aperture);
                            assert_eq!(item.pixel_depths, original.pixel_depths);
                            assert_eq!(item.av1_config, original.av1_config);
                            assert_eq!(item.hevc_config, original.hevc_config);
                            assert_eq!(item.data, original.data);
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn merge_encoder_padding_into_the_requested_crop_in_display_coordinates() {
    // 95x63 in a 96x64 frame. Rotation and reflection move the one-pixel
    // right and bottom padding to different edges before the new crop.
    let color = single(false, 1, 95, 63);
    let alpha = single(false, 0, 95, 63);
    let crop = Crop {
        left: 3,
        top: 5,
        width: 40,
        height: 42,
    };
    let cases: &[(&[GridTransform], usize, (u32, u32))] = &[
        (&[crop, Rotate(3), Mirror(1)], 0, (3, 5)),
        (&[Rotate(1), crop, Mirror(1)], 1, (3, 6)),
        (&[Rotate(2), crop], 1, (4, 6)),
        (&[Rotate(3), crop], 1, (4, 5)),
        (&[Rotate(3), Mirror(0), crop], 2, (4, 6)),
        (&[Mirror(1), Rotate(1), crop], 2, (3, 5)),
        (&[Mirror(0), crop, Rotate(2)], 1, (3, 6)),
    ];
    for &(ops, at, (left, top)) in cases {
        let file = mux_image_with_transforms(&color, Some(&alpha), true, ops).unwrap();
        assert!(
            FileType::parse(&file)
                .unwrap()
                .compatible_brands()
                .all(|b| &b != b"miaf")
        );
        let index = ImageIndex::parse(&file).unwrap();
        for id in [1, 2] {
            let item = index.resolve(id).unwrap();
            let (orientations, crop_index) = index.coded_transforms(id).unwrap();
            assert_eq!(crop_index, at);
            assert_eq!(orientations.len(), ops.len() - 1);
            let swapped = ops[..at].iter().any(|op| matches!(op, Rotate(1 | 3)));
            let (w, h) = if swapped { (64, 96) } else { (96, 64) };
            assert_eq!(
                grid_crop(w, h, item.clean_aperture.unwrap()).unwrap(),
                (left, top, 40, 42)
            );
        }
    }
}

#[test]
fn fractional_apertures_keep_their_pixel_rectangle_and_raw_fields_when_unpadded() {
    let mut payload = [0; 32];
    for (field, value) in payload
        .chunks_exact_mut(4)
        .zip([101i32, 2, 117, 2, -1, 2, 1, 2])
    {
        field.copy_from_slice(&value.to_be_bytes());
    }
    for av1 in [false, true] {
        let tile = single(av1, 3, 95, 63);
        let out =
            mux_image_with_transforms(&tile, None, false, &[Rotate(3), CleanAperture(payload)])
                .unwrap();
        let item = PrimaryItem::parse(&out).unwrap();
        let clap = item.clean_aperture.unwrap();
        if av1 {
            assert_eq!(clap, payload);
        }
        let (x, y, w, h) = grid_crop(63, 95, &payload).unwrap();
        assert_eq!(
            grid_crop(item.height, item.width, clap).unwrap(),
            (x + u32::from(!av1), y, w, h)
        );
    }
}

#[test]
fn retain_hdr10_profile_and_packet() {
    for transfer in [16, 18] {
        let color = SingleImage::Avif {
            config: [0x81, 0, 0x4c, 0],
            packet: &[7, 8, 9],
        }
        .mux_hdr10(80, 64, transfer)
        .unwrap();
        let file = mux_image_with_transforms(&color, None, false, &[Rotate(3)]).unwrap();
        super::compare_item(&ImageIndex::parse(&file).unwrap(), 1, &color);
    }
}

#[test]
fn reject_invalid_layouts_and_transform_chains() {
    let color = single(false, 1, 95, 63);
    let mask = single(false, 0, 95, 63);
    let crop = Crop {
        left: 0,
        top: 0,
        width: 95,
        height: 63,
    };
    for ops in [
        &[Mirror(2)][..],
        &[Rotate(4)],
        &[Rotate(1), Rotate(2)],
        &[Mirror(1), Mirror(0)],
        &[crop, crop],
        &[CleanAperture([0; 32])],
        &[Rotate(1), crop],
        &[Crop {
            left: 1,
            top: 0,
            width: 95,
            height: 63,
        }],
        &[crop, Rotate(1), Mirror(1), crop],
    ] {
        assert!(mux_image_with_transforms(&color, Some(&mask), false, ops).is_err());
    }
    for bad in [
        single(true, 0, 95, 63),
        single(false, 0, 96, 64),
        color.clone(),
    ] {
        assert!(mux_image_with_transforms(&color, Some(&bad), false, &[]).is_err());
    }
    assert!(mux_image_with_transforms(&color, None, true, &[]).is_err());
    let pair = mux_alpha(&color, &mask, false).unwrap();
    assert!(mux_image_with_transforms(&pair, None, false, &[Rotate(1)]).is_err());
    let huge = single(true, 1, 12000, 12000);
    assert_eq!(
        mux_image_with_transforms(&huge, None, false, &[]),
        Err(ItemError::Limit)
    );
}

// libheif 1.23.7 tests/clap_zero_size.cc, oversized clean aperture on write.
#[test]
fn explicit_aperture_cannot_exceed_the_visible_image() {
    let color = single(true, 3, 150, 250);
    for (width, height) in [(200, 100), (100, 300)] {
        let ops = [GridTransform::Crop {
            left: 0,
            top: 0,
            width,
            height,
        }];
        assert!(matches!(
            mux_image_with_transforms(&color, None, false, &ops),
            Err(ItemError::Invalid(_))
        ));
    }
}
