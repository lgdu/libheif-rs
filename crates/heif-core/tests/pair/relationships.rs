// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{compare_item, offset, picture, single};
use heif_core::{
    FileType, ImageCollection, ImageIndex, ItemError, PrimaryItem, SingleImage, mux_alpha,
    mux_images, mux_thumbnail,
};

#[test]
fn reopen_detach_and_rebind_without_reencoding() {
    for av1 in [true, false] {
        let first = picture(av1, 3, 129, 97, 12, true);
        let second = picture(av1, 1, 129, 97, 12, true);
        let depth = picture(av1, 0, 63, 51, 10, true);
        let alpha = picture(av1, 0, 129, 97, 12, true);
        let thumb = single(av1, 1, 64, 48);
        let files = [&first, &second, &depth, &alpha, &thumb].map(Vec::as_slice);
        let mut collection = ImageCollection::new(&files[..2], 2).unwrap();
        assert_eq!(collection.append(&depth).unwrap(), 3);
        assert_eq!(collection.append(&alpha).unwrap(), 4);
        assert_eq!(collection.append(&thumb).unwrap(), 5);
        collection.set_thumbnail(5, 1).unwrap();
        collection.set_alpha(4, 2, true).unwrap();
        collection.set_depth(3, 2).unwrap();
        let bytes = collection.write().unwrap();
        let index = ImageIndex::parse(&bytes).unwrap();
        assert_eq!(index.primary_id(), 2);
        assert!(index.top_level_images().map(|i| i.id).eq([1, 2]));
        assert!(index.thumbnails(1).eq([5]));
        assert_eq!(index.alpha_image_id(2).unwrap(), Some(4));
        assert_eq!(index.depth_image_id(2).unwrap(), Some(3));
        assert!(
            index
                .references()
                .any(|e| (e.kind, e.from, e.to) == (*b"prem", 2, 4))
        );
        let mut edit = ImageCollection::from_file(&bytes).unwrap();
        assert_eq!(edit.write().unwrap(), bytes);
        edit.set_primary(1).unwrap();
        edit.set_alpha(4, 1, false).unwrap();
        edit.set_depth(3, 1).unwrap();
        edit.set_thumbnail(5, 2).unwrap();
        let edited = edit.write().unwrap();
        let index = ImageIndex::parse(&edited).unwrap();
        assert_eq!(index.primary_id(), 1);
        assert_eq!(index.alpha_image_id(1).unwrap(), Some(4));
        assert_eq!(index.depth_image_id(1).unwrap(), Some(3));
        assert!(index.thumbnails(2).eq([5]));
        assert!(index.auxiliary_images(2).next().is_none());
        assert!(index.references().all(|e| e.kind != *b"prem"));
        for (i, file) in files.iter().enumerate() {
            assert_eq!(
                index.resolve(i as u32 + 1).unwrap().data,
                PrimaryItem::parse(file).unwrap().data
            );
        }
        for id in 3..=5 {
            edit.detach(id).unwrap();
        }
        edit.set_primary(5).unwrap();
        assert_eq!(edit.write().unwrap(), mux_images(&files, 5).unwrap());
    }
}

#[test]
fn reject_invalid_edits_atomically_and_recompute_brands_after_replacement() {
    let big = single(false, 1, 128, 96);
    let other = picture(false, 3, 128, 96, 8, true);
    let small = single(false, 1, 32, 24);
    let mask = single(false, 0, 128, 96);
    let deep = picture(false, 0, 128, 96, 10, true);
    let cropped = single(false, 0, 127, 95);
    let foreign = single(true, 1, 128, 96);
    let mut graph =
        ImageCollection::new(&[&big, &other, &mask, &deep, &small, &mask, &cropped], 1).unwrap();
    graph.set_thumbnail(5, 2).unwrap();
    graph.set_alpha(3, 1, true).unwrap();
    graph.set_depth(4, 1).unwrap();
    let before = graph.write().unwrap();
    for id in [0, 8, u32::MAX] {
        assert!(graph.set_primary(id).is_err());
        assert!(graph.set_alpha(3, id, true).is_err());
        assert!(graph.set_depth(id, 1).is_err());
        assert!(graph.replace(id, &big).is_err());
        assert!(graph.detach(id).is_err());
    }
    assert!(graph.append(&foreign).is_err());
    assert!(graph.set_primary(5).is_err());
    assert!(graph.set_thumbnail(2, 2).is_err());
    assert!(graph.set_thumbnail(1, 2).is_err());
    assert!(graph.set_thumbnail(6, 2).is_err());
    assert!(graph.set_thumbnail(5, 3).is_err());
    assert!(graph.set_depth(2, 1).is_err());
    assert!(graph.set_depth(5, 2).is_err());
    assert!(graph.set_depth(6, 1).is_err());
    assert!(graph.set_alpha(6, 1, false).is_err());
    assert!(graph.set_alpha(4, 5, false).is_err());
    assert!(graph.set_alpha(7, 2, false).is_err());
    assert!(graph.replace(1, &small).is_err());
    assert!(graph.replace(2, &small).is_err());
    assert!(graph.replace(3, &cropped).is_err());
    assert!(graph.replace(4, &big).is_err());
    assert!(graph.replace(5, &foreign).is_err());
    assert_eq!(graph.write().unwrap(), before);
    graph.replace(1, &other).unwrap();
    let after = graph.write().unwrap();
    assert_ne!(
        FileType::parse(&before).unwrap(),
        FileType::parse(&after).unwrap()
    );
    assert_eq!(
        FileType::parse(&after).unwrap(),
        FileType::parse(&other).unwrap()
    );
    assert_eq!(
        ImageCollection::from_file(&after).unwrap().write().unwrap(),
        after
    );
}

#[test]
fn reopen_pairs_and_preserve_nonessential_extensions_across_edits() {
    let image = single(true, 1, 128, 96);
    let mask = single(true, 0, 128, 96);
    let thumb = single(true, 1, 64, 48);
    for bytes in [
        mux_alpha(&image, &mask, true).unwrap(),
        mux_thumbnail(&image, &thumb).unwrap(),
    ] {
        assert_eq!(
            ImageCollection::from_file(&bytes).unwrap().write().unwrap(),
            bytes
        );
    }
    let spaced = SingleImage::Avif {
        config: [0x81, 0, 0x0c, 0],
        packet: &[1, 3, 5],
    }
    .with_pixel_aspect_ratio(4, 3)
    .mux(128, 96)
    .unwrap();
    let mut opaque = spaced.clone();
    let data = offset(&opaque, b"pasp");
    opaque[data - 4..data].copy_from_slice(b"xtra");
    for (file, tag) in [(&opaque, b"xtra"), (&spaced, b"pasp")] {
        let mut graph = ImageCollection::from_file(file).unwrap();
        assert_eq!(graph.write().unwrap(), *file);
        graph.append(&thumb).unwrap();
        graph.set_thumbnail(2, 1).unwrap();
        let output = graph.write().unwrap();
        let pos = offset(&output, tag);
        assert_eq!(output[pos..pos + 8], file[data..data + 8]);
        let index = ImageIndex::parse(&output).unwrap();
        assert_eq!(
            index.primary().unwrap().pixel_aspect_ratio,
            (*tag == *b"pasp").then_some((4, 3))
        );
        compare_item(&index, 2, &thumb);
        assert_eq!(
            ImageCollection::from_file(&output)
                .unwrap()
                .write()
                .unwrap(),
            output
        );
    }
    let ipma = offset(&opaque, b"ipma");
    opaque[ipma + 14] |= 0x80;
    assert!(ImageCollection::from_file(&opaque).is_err());
}

#[test]
fn reject_incomplete_or_unrepresentable_collections() {
    let main = single(true, 1, 128, 96);
    let mask = single(true, 0, 128, 96);
    let mut graph = ImageCollection::new(&[&main, &mask, &mask], 1).unwrap();
    graph.set_alpha(2, 1, true).unwrap();
    graph.set_depth(3, 1).unwrap();
    let file = graph.write().unwrap();
    for n in 0..file.len() {
        assert!(ImageCollection::from_file(&file[..n]).is_err());
    }
    for (tag, delta) in [
        (b"auxl", -4),
        (b"auxl", 1),
        (b"auxl", 3),
        (b"auxl", 5),
        (b"prem", 1),
        (b"prem", 5),
        (b"auxC", 5),
        (b"iloc", 15),
        (b"ipma", 11),
        (b"infe", 3),
        (b"pitm", 5),
        (b"ftyp", 0),
    ] {
        let mut invalid = file.clone();
        let pos = offset(&file, tag).checked_add_signed(delta).unwrap();
        invalid[pos] ^= 0x02;
        assert!(
            ImageCollection::from_file(&invalid).is_err(),
            "{tag:?} {delta}"
        );
    }
}

#[test]
fn a_thousand_images_and_references_round_trip_without_id_truncation() {
    let color = single(true, 1, 64, 64);
    let mask = single(true, 0, 64, 64);
    let mut files = vec![color.as_slice(); 500];
    files.extend([mask.as_slice(); 500]);
    let mut graph = ImageCollection::new(&files, 500).unwrap();
    assert_eq!(graph.append(&color), Err(ItemError::Limit));
    for master in 1..=500 {
        graph.set_alpha(500 + master, master, true).unwrap();
    }
    let file = graph.write().unwrap();
    let index = ImageIndex::parse(&file).unwrap();
    assert_eq!(index.references().count(), 1000);
    assert_eq!(index.alpha_image_id(500).unwrap(), Some(1000));
    assert_eq!(
        ImageCollection::from_file(&file).unwrap().write().unwrap(),
        file
    );
}

#[test]
fn retain_uuid_user_type_and_payload_after_primary_switch() {
    let mut custom = SingleImage::Avif {
        config: [0x81, 0, 0x0c, 0],
        packet: &[1, 3, 5],
    }
    .with_pixel_aspect_ratio(4, 3)
    .mux(128, 96)
    .unwrap();
    let data = offset(&custom, b"pasp");
    custom[data - 4..data].copy_from_slice(b"uuid");
    assert!(ImageCollection::from_file(&custom).is_err());
    // Prepend a 16-byte user type. Update the ancestor sizes and mdat offset.
    let mut pointers = [b"meta", b"iprp", b"ipco", b"uuid"]
        .map(|tag| offset(&custom, tag) - 8)
        .to_vec();
    pointers.push(offset(&custom, b"iloc") + 12);
    for pos in pointers {
        let old = u32::from_be_bytes(custom[pos..pos + 4].try_into().unwrap());
        custom[pos..pos + 4].copy_from_slice(&(old + 16).to_be_bytes());
    }
    custom.splice(data..data, 0..16u8);
    let mut graph = ImageCollection::from_file(&custom).unwrap();
    let second = single(true, 3, 128, 96);
    graph.append(&second).unwrap();
    graph.set_primary(2).unwrap();
    let bytes = graph.write().unwrap();
    let pos = offset(&bytes, b"uuid");
    assert_eq!(bytes[pos..pos + 24], custom[data..data + 24]);
    assert_eq!(
        ImageCollection::from_file(&bytes).unwrap().write().unwrap(),
        bytes
    );
}

#[test]
fn retain_raw_pixel_spacing_including_zero() {
    for (h, v) in [(0, 2), (2, 0), (u32::MAX, 7)] {
        let file = SingleImage::Avif {
            config: [0x81, 0, 0x0c, 0],
            packet: &[1, 2, 3],
        }
        .with_pixel_aspect_ratio(h, v)
        .mux(64, 64)
        .unwrap();
        let graph = ImageCollection::from_file(&file).unwrap();
        assert_eq!(graph.write().unwrap(), file);
    }
}

#[test]
fn normalize_pitm_only_heic_switches_but_reject_unrelated_brands() {
    let first = single(false, 1, 128, 96);
    for second in [
        single(false, 1, 63, 63),
        picture(false, 3, 64, 64, 12, true),
        single(false, 3, 64, 64),
    ] {
        let files = [first.as_slice(), second.as_slice()];
        let original = mux_images(&files, 1).unwrap();
        let switched = ImageIndex::parse(&original)
            .unwrap()
            .file_with_primary(2)
            .unwrap();
        assert_eq!(
            FileType::parse(&switched).unwrap(),
            FileType::parse(&first).unwrap()
        );
        let normalized = ImageCollection::from_file(&switched)
            .unwrap()
            .write()
            .unwrap();
        assert_eq!(normalized, mux_images(&files, 2).unwrap());
        assert_ne!(
            FileType::parse(&normalized).unwrap(),
            FileType::parse(&first).unwrap()
        );
        // A brand matching only a thumbnail is not a previous top-level brand.
        let mut edit = ImageCollection::new(&files, 1).unwrap();
        edit.set_thumbnail(2, 1).unwrap();
        let mut invalid = edit.write().unwrap();
        // Preserve the size of ftyp by replacing its contents with a full
        // heix / miaf claim that only the last thumbnail can make.
        let at = offset(&invalid, b"ftyp");
        invalid[at..at + 20].copy_from_slice(b"heix\0\0\0\0mif1heixmiaf");
        assert!(ImageCollection::from_file(&invalid).is_err());
    }
}

#[test]
fn attaching_and_replacing_mixed_depth_alpha_preserves_both_configs() {
    for av1 in [true, false] {
        let base = picture(av1, 3, 128, 96, 8, true);
        let mask = picture(av1, 0, 128, 96, 10, true);
        let other = picture(av1, 0, 128, 96, 12, true);
        let mut edit = ImageCollection::new(&[&base, &mask], 1).unwrap();
        edit.set_alpha(2, 1, true).unwrap();
        for (depth, source) in [(10, &mask), (12, &other)] {
            if depth == 12 {
                edit.replace(2, source).unwrap();
            }
            let file = edit.write().unwrap();
            let index = ImageIndex::parse(&file).unwrap();
            assert_eq!(index.alpha_image_id(1).unwrap(), Some(2));
            assert_eq!(index.primary().unwrap().pixel_depths.unwrap(), &[8; 3]);
            assert_eq!(index.resolve(2).unwrap().pixel_depths.unwrap(), &[depth]);
            assert_eq!(
                index.resolve(2).unwrap().data,
                heif_core::PrimaryItem::parse(source).unwrap().data
            );
        }
    }
}

#[test]
fn movie_collection_preserves_calibrations_and_relationships() {
    use heif_core::{CameraIntrinsics, DepthRepresentation, DepthType, SequenceCover};
    for av1 in [true, false] {
        let first = picture(av1, 1, 96, 64, 8, true);
        let second = picture(av1, 1, 64, 64, 10, true);
        let depth = picture(av1, 0, 32, 24, 12, true);
        let alpha = picture(av1, 0, 64, 64, 10, true);
        let thumb = single(av1, 1, 16, 16);
        let mut collection =
            ImageCollection::new(&[&first, &second, &depth, &alpha, &thumb], 2).unwrap();
        let info = DepthRepresentation {
            z_near: Some(0.25),
            z_far: Some(20.),
            ..DepthRepresentation::new(DepthType::UniformZ)
        };
        let cam = CameraIntrinsics {
            focal_length_x: 0.5,
            focal_length_y: None,
            principal_point_x: 0.5,
            principal_point_y: 0.5,
            skew: 0.,
        };
        assert!(collection.set_depth_representation(3, Some(&info)).is_err());
        collection.set_thumbnail(5, 1).unwrap();
        collection.set_alpha(4, 2, true).unwrap();
        collection.set_depth(3, 2).unwrap();
        collection.set_depth_representation(3, Some(&info)).unwrap();
        collection.set_camera_intrinsics(3, Some(&cam)).unwrap();
        let bytes = collection.write().unwrap();
        assert_eq!(SequenceCover::parse(&bytes).unwrap().is_avif(), av1);
        let index = ImageIndex::parse(&bytes).unwrap();
        assert_eq!(index.depth_representation(1).unwrap(), None);
        assert_eq!(index.depth_representation(2).unwrap(), Some(info.clone()));
        assert_eq!(index.camera_intrinsics(3).unwrap(), Some(cam));
        assert_eq!(index.camera_intrinsics(2).unwrap(), None);
        let mut edit = ImageCollection::from_file(&bytes).unwrap();
        assert_eq!(edit.write().unwrap(), bytes);
        let mut invalid = info.clone();
        invalid.z_near = Some(f64::NAN);
        assert!(edit.set_depth_representation(3, Some(&invalid)).is_err());
        assert_eq!(edit.write().unwrap(), bytes);
        edit.detach(3).unwrap();
        edit.set_depth(3, 1).unwrap();
        edit.set_camera_intrinsics(3, None).unwrap();
        let changed = edit.write().unwrap();
        let new = ImageIndex::parse(&changed).unwrap();
        assert_eq!(new.depth_representation(1).unwrap(), None);
        assert_eq!(new.camera_intrinsics(3).unwrap(), None);
        let mut bad = bytes.clone();
        let pos = bad.windows(3).position(|w| w == [0x4e, 1, 177]).unwrap();
        bad[pos - 4] = 1;
        let index = ImageIndex::parse(&bad).unwrap();
        assert_eq!(index.depth_image_id(2).unwrap(), Some(3));
        assert!(index.depth_representation(2).is_err());
        assert!(SequenceCover::parse(&bad).is_err());
    }
}

#[test]
fn stereo_camera_uuid_properties_roundtrip_and_replace() {
    use heif_core::{CameraExtrinsics, CameraIntrinsics, StillEdits};
    let first = single(false, 1, 64, 64);
    let second = single(false, 1, 64, 64);
    let input = ImageCollection::new(&[&first, &second], 1).unwrap();
    let camera = CameraIntrinsics {
        focal_length_x: 1.,
        focal_length_y: None,
        principal_point_x: 0.5,
        principal_point_y: 0.5,
        skew: 0.,
    };
    let pose = CameraExtrinsics {
        position: [Some(64000), None, None],
        large_orientation: true,
        ..Default::default()
    };
    let mut edits = StillEdits::default();
    let intrinsic = 0x22cc04c7_d6d9_4e07_9d90_4eb6ecbaf3a3_u128.to_be_bytes();
    let extrinsic = 0x4363e914_5b7d_4aab_97ae_bea69803b434_u128.to_be_bytes();
    for (id, bytes) in [
        (intrinsic, camera.to_cmin().unwrap()),
        (extrinsic, pose.to_cmex().unwrap()),
    ] {
        edits
            .property(2, 2, *b"uuid", [&id[..], &bytes].concat(), false)
            .unwrap();
    }
    let mut unrelated = intrinsic;
    unrelated[15] ^= 1;
    edits
        .property(2, 2, *b"uuid", unrelated.to_vec(), false)
        .unwrap();
    let file = input.write_with_items(&edits).unwrap();
    let index = ImageIndex::parse(&file).unwrap();
    assert_eq!(index.camera_intrinsics(1).unwrap(), None);
    assert_eq!(index.camera_intrinsics(2).unwrap(), Some(camera));
    assert_eq!(index.camera_extrinsics(2).unwrap(), Some(pose));
    let mut reopened = ImageCollection::from_file(&file).unwrap();
    assert_eq!(reopened.write().unwrap(), file);
    reopened.set_camera_intrinsics(2, None).unwrap();
    let new_pose = CameraExtrinsics::default();
    reopened.set_camera_extrinsics(2, Some(&new_pose)).unwrap();
    let changed = reopened.write().unwrap();
    let index = ImageIndex::parse(&changed).unwrap();
    assert_eq!(index.camera_intrinsics(2).unwrap(), None);
    assert_eq!(index.camera_extrinsics(2).unwrap(), Some(new_pose));
    assert!(changed.windows(16).any(|b| b == unrelated));
    edits
        .property(2, 2, *b"cmin", camera.to_cmin().unwrap(), false)
        .unwrap();
    let duplicate = input.write_with_items(&edits).unwrap();
    assert!(
        ImageIndex::parse(&duplicate)
            .unwrap()
            .camera_intrinsics(2)
            .is_err()
    );
}

#[test]
fn author_mixed_thumbnail_then_edit_existing_item_without_reencoding() {
    use heif_core::RegionWriter;
    for av1 in [false, true] {
        let main = single(av1, 1, 128, 96);
        let thumbnail = single(!av1, 1, 48, 32);
        let files = [main.as_slice(), thumbnail.as_slice()];
        assert!(ImageCollection::new(&files, 1).is_err());
        let set = ImageCollection::for_encoding(&files, 1).unwrap();
        let before = set.write().unwrap();
        let edit = RegionWriter::new(&before).unwrap();
        assert!(edit.write_with_reference(*b"thmb", 2, &[2]).is_err());
        assert!(edit.write_with_reference(*b"thmb", 2, &[3]).is_err());
        assert!(edit.write_with_name(99, b"missing").is_err());
        assert!(edit.write_with_name(1, b"embedded\0zero").is_err());
        let named = edit.write_with_name(2, b"preview").unwrap();
        let bytes = RegionWriter::new(&named)
            .unwrap()
            .write_with_reference(*b"thmb", 2, &[1])
            .unwrap();
        let index = ImageIndex::parse(&bytes).unwrap();
        assert_eq!(index.primary_id(), 1);
        assert!(index.thumbnails(1).eq([2]));
        assert!(index.top_level_images().map(|i| i.id).eq([1]));
        assert!(bytes.windows(8).any(|slice| slice == b"preview\0"));
        for (id, file) in (1..).zip(files) {
            let original = PrimaryItem::parse(file).unwrap();
            let image = index.resolve(id).unwrap();
            assert_eq!(image.kind, original.kind);
            assert_eq!(image.data, original.data);
        }
    }
}

#[test]
fn detach_one_master_preserves_other_edges_and_media() {
    use heif_core::RegionWriter;
    for av1 in [true, false] {
        let photos = [
            picture(av1, 3, 128, 96, 8, true),
            picture(av1, 1, 128, 96, 8, true),
            picture(av1, 3, 128, 96, 8, true),
            picture(av1, 0, 64, 48, 8, true),
            picture(av1, 0, 128, 96, 8, true),
            single(av1, 1, 64, 48),
        ];
        let files = photos.each_ref().map(Vec::as_slice);
        let mut collection = ImageCollection::new(&files, 1).unwrap();
        collection.set_depth(4, 1).unwrap();
        collection.set_alpha(5, 1, true).unwrap();
        let mut data = collection.write().unwrap();
        for (kind, child, owners) in [(*b"thmb", 6, &[1, 2, 3][..]), (*b"auxl", 4, &[2, 3][..])] {
            data = RegionWriter::new(&data)
                .unwrap()
                .write_with_reference(kind, child, owners)
                .unwrap();
        }
        for master in 1..=3 {
            let source = RegionWriter::new(&data).unwrap();
            assert!(
                source
                    .write_without_image_reference(*b"dimg", 4, master)
                    .is_err()
            );
            assert!(
                source
                    .write_without_image_reference(*b"auxl", 5, 1)
                    .is_err()
            );
            let a = source
                .write_without_image_reference(*b"auxl", 4, master)
                .unwrap();
            let edit = RegionWriter::new(&a).unwrap();
            assert!(
                edit.write_without_image_reference(*b"auxl", 4, master)
                    .is_err()
            );
            let b = edit
                .write_without_image_reference(*b"thmb", 6, master)
                .unwrap();
            let index = ImageIndex::parse(&b).unwrap();
            assert_eq!(index.primary_id(), 1);
            assert!(index.top_level_images().map(|i| i.id).eq(1..=3));
            assert_eq!(index.alpha_image_id(1).unwrap(), Some(5));
            for id in 1..=3 {
                assert_eq!(
                    index.depth_image_id(id).unwrap(),
                    (id != master).then_some(4)
                );
                assert!(index.thumbnails(id).eq((id != master).then_some(6)));
            }
            let remaining: Vec<_> = (1..=3).filter(|&i| i != master).collect();
            assert!(index.reference_groups(6).eq([(*b"thmb", remaining)]));
            for (i, file) in files.iter().enumerate() {
                assert_eq!(
                    index.resolve(i as u32 + 1).unwrap().data,
                    PrimaryItem::parse(file).unwrap().data
                );
            }
        }
    }
}
