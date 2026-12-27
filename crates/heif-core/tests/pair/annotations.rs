// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{compare_item, single};
use heif_core::{
    AnnotationWriter, ImageIndex, ItemMetadata, OmafProjection, TaiClockInfo, TaiTimestamp,
    TextItem, mux_images,
};

fn fields() -> ItemMetadata {
    ItemMetadata {
        clock: Some(TaiClockInfo {
            time_uncertainty: u64::MAX,
            clock_resolution: u32::MAX,
            clock_drift_rate: i32::MIN,
            clock_type: 2,
        }),
        timestamp: Some(TaiTimestamp {
            tai_timestamp: u64::MAX,
            synchronization_state: true,
            timestamp_generation_failure: true,
            timestamp_is_modified: true,
        }),
        content_id: Some("图像".into()),
        component_ids: vec!["".into(), "chroma".into()],
        projection: OmafProjection::Cubemap,
    }
}

fn caption() -> TextItem {
    TextItem {
        content_type: "text/plain".into(),
        language: Some("zh-Hans".into()),
        text: "字幕 🏔\n文".into(),
    }
}

#[test]
fn shared_annotations_survive_repacking_without_duplicate_properties() {
    for av1 in [true, false] {
        let a = single(av1, 1, 64, 64);
        let b = single(av1, 1, 128, 64);
        let src = mux_images(&[&a, &b], 1).unwrap();
        let mut w = AnnotationWriter::new(&src).unwrap();
        let id = w.add_text(&[1, 2], &caption()).unwrap();
        let bare = TextItem {
            language: None,
            ..caption()
        };
        let id2 = w.add_text(&[2], &bare).unwrap();
        w.set_item_metadata(1, &fields()).unwrap();
        w.set_item_metadata(2, &fields()).unwrap();
        let mut file = w.write().unwrap();
        for n in 0..25 {
            let index = ImageIndex::parse(&file).unwrap();
            assert_eq!(index.text_item_ids(1).collect::<Vec<_>>(), [id]);
            assert_eq!(index.text_item_ids(2).collect::<Vec<_>>(), [id, id2]);
            assert_eq!(index.text_item(id).unwrap(), caption());
            assert_eq!(index.text_item(id2).unwrap(), bare);
            assert_eq!(index.item_metadata(1).unwrap(), fields());
            assert_eq!(
                index.item_metadata(2).unwrap(),
                if n == 0 {
                    fields()
                } else {
                    ItemMetadata::default()
                }
            );
            compare_item(&index, 1, &a);
            compare_item(&index, 2, &b);
            let mut next = AnnotationWriter::new(&file).unwrap();
            next.set_item_metadata(1, &fields()).unwrap();
            next.set_item_metadata(2, &ItemMetadata::default()).unwrap();
            file = next.write().unwrap();
        }
    }
}

#[test]
fn invalid_annotation_does_not_consume_id() {
    let f = single(true, 1, 64, 64);
    assert_eq!(ImageIndex::parse(&f).unwrap().text_item_ids(1).count(), 0);
    let mut w = AnnotationWriter::new(&f).unwrap();
    for targets in [&[1, 1][..], &[], &[2]] {
        assert!(w.add_text(targets, &caption()).is_err());
    }
    for t in [
        TextItem {
            text: String::new(),
            ..caption()
        },
        TextItem {
            content_type: "image/jpeg".into(),
            ..caption()
        },
        TextItem {
            text: "a\0b".into(),
            ..caption()
        },
        TextItem {
            language: Some("z\0".into()),
            ..caption()
        },
        TextItem {
            content_type: String::new(),
            ..caption()
        },
    ] {
        assert!(w.add_text(&[1], &t).is_err());
    }
    for m in [
        ItemMetadata {
            projection: OmafProjection::Reserved(32),
            ..fields()
        },
        ItemMetadata {
            component_ids: vec![String::new(); 257],
            ..fields()
        },
        ItemMetadata {
            clock: Some(TaiClockInfo {
                clock_type: 4,
                ..Default::default()
            }),
            ..fields()
        },
    ] {
        assert!(w.set_item_metadata(1, &m).is_err());
    }
    assert_eq!(w.add_text(&[1], &caption()).unwrap(), 2);
    let mut bytes = w.write().unwrap();
    let i = bytes.windows(4).position(|b| b == b"elng").unwrap();
    bytes[i + 8] = 255;
    let index = ImageIndex::parse(&bytes).unwrap();
    assert!(index.text_item(2).is_err());
    compare_item(&index, 1, &f);
}

#[test]
fn essential_projection_requires_a_known_format() {
    for av1 in [true, false] {
        let src = single(av1, 1, 64, 64);
        let mut w = AnnotationWriter::new(&src).unwrap();
        w.set_item_metadata(
            1,
            &ItemMetadata {
                projection: OmafProjection::Cubemap,
                ..Default::default()
            },
        )
        .unwrap();
        let mut file = w.write().unwrap();
        let at = file.windows(4).position(|b| b == b"ipma").unwrap();
        let count = file[at + 14] as usize;
        file[at + 14 + count] |= 128;
        let projection = file.windows(4).position(|b| b == b"prfr").unwrap();
        for (value, supported) in [(1, true), (0, true), (31, false)] {
            file[projection + 8] = value;
            let index = ImageIndex::parse(&file).unwrap();
            assert_eq!(index.resolve(1).is_ok(), supported);
        }
        file[projection + 4] = 1;
        assert!(ImageIndex::parse(&file).unwrap().item_metadata(1).is_err());
    }
}

#[cfg(feature = "compression")]
#[test]
fn shared_caption_replacement_keeps_id_targets_and_bounded_expansion() {
    use heif_core::TextCompression::*;
    let a = single(true, 1, 64, 64);
    let file = mux_images(&[&a, &a], 1).unwrap();
    let mut w = AnnotationWriter::new(&file).unwrap();
    let key = w.add_text(&[1, 2], &caption()).unwrap();
    let mut file = w.write().unwrap();
    for code in [Deflate, Zlib, Brotli, heif_core::TextCompression::None] {
        let text = TextItem {
            language: Option::None,
            text: "压缩文字".repeat(999),
            ..caption()
        };
        let mut w = AnnotationWriter::new(&file).unwrap();
        w.replace_text(key, &text, code).unwrap();
        assert!(w.replace_text(key, &caption(), code).is_err());
        file = w.write().unwrap();
        let idx = ImageIndex::parse(&file).unwrap();
        for id in [1, 2] {
            assert_eq!(idx.text_item_ids(id).collect::<Vec<_>>(), [key]);
        }
        assert_eq!(idx.text_compression(key).unwrap(), code);
        assert_eq!(
            idx.text_item_with_limit(key, text.text.len() - 1),
            Err(heif_core::ItemError::Limit)
        );
        assert_eq!(
            idx.text_item_with_limit(key, text.text.len()).unwrap(),
            text
        );
        assert!(!file.windows(7).any(|s| s == b"zh-Hans"));
    }
}

#[cfg(not(feature = "compression"))]
#[test]
fn disabled_compression_cannot_mislabel_plain_captions() {
    let a = single(true, 1, 64, 64);
    let mut w = AnnotationWriter::new(&a).unwrap();
    assert!(
        w.add_text_with_compression(&[1], &caption(), heif_core::TextCompression::Zlib)
            .is_err()
    );
    assert_eq!(w.add_text(&[1], &caption()).unwrap(), 2);
}

#[test]
fn camera_transfer_updates_just_the_selected_item_across_codecs() {
    use heif_core::{CameraCalibration, CameraExtrinsics, CameraIntrinsics};
    let pose = CameraExtrinsics {
        position: [Some(i32::MIN), None, Some(0)],
        world_coordinate_system_id: Some(u32::MAX),
        ..Default::default()
    };
    let model = CameraIntrinsics {
        focal_length_x: -0.5,
        focal_length_y: Some(0.0),
        principal_point_x: 1.25,
        principal_point_y: -0.5,
        skew: 0.25,
    };
    let camera = CameraCalibration::new(Some(&model), Some(&pose)).unwrap();
    let partial = CameraCalibration::new(None, Some(&pose)).unwrap();
    for av1 in [true, false] {
        let transfer = {
            let src = single(av1, 1, 64, 64);
            let mut w = AnnotationWriter::new(&src).unwrap();
            w.set_camera_calibration(1, &camera).unwrap();
            let bytes = w.write().unwrap();
            ImageIndex::parse(&bytes)
                .unwrap()
                .camera_calibration(1)
                .unwrap()
        };
        let dst = single(!av1, 1, 64, 64);
        let mut file = mux_images(&[&dst, &dst], 1).unwrap();
        for next in [&transfer, &partial, &CameraCalibration::default()] {
            let mut w = AnnotationWriter::new(&file).unwrap();
            assert!(w.set_camera_calibration(3, next).is_err());
            w.set_item_metadata(1, &fields()).unwrap();
            w.set_camera_calibration(1, next).unwrap();
            w.set_camera_calibration(2, &transfer).unwrap();
            file = w.write().unwrap();
            let idx = ImageIndex::parse(&file).unwrap();
            assert_eq!(idx.camera_calibration(1).unwrap(), *next);
            assert_eq!(idx.camera_calibration(2).unwrap(), camera);
            assert_eq!(idx.item_metadata(1).unwrap(), fields());
            compare_item(&idx, 1, &dst);
            compare_item(&idx, 2, &dst);
        }
    }
}

#[test]
fn camera_preserves_alias_bytes_and_rejects_ambiguous_models() {
    use heif_core::{BoxView, CameraCalibration};
    let mut data = 0x22cc04c7_d6d9_4e07_9d90_4eb6ecbaf3a3_u128
        .to_be_bytes()
        .to_vec();
    data.extend_from_slice(&[0, 0, 31, 0]);
    for v in [i32::MIN, 0, i32::MAX] {
        data.extend_from_slice(&v.to_be_bytes());
    }
    let uuid = BoxView {
        kind: *b"uuid",
        payload_offset: 0,
        payload: &data,
    };
    let bare = BoxView {
        kind: *b"cmin",
        payload: &data[16..],
        ..uuid
    };
    assert!(CameraCalibration::from_properties(&[uuid, bare]).is_err());
    assert!(
        CameraCalibration::from_properties(&[BoxView {
            payload: &data[..17],
            ..uuid
        }])
        .is_err()
    );
    let alias = CameraCalibration::from_properties(&[uuid]).unwrap();
    assert_eq!(alias.properties(), &[(*b"uuid", data)]);
    let dst = single(true, 1, 64, 64);
    let mut w = AnnotationWriter::new(&dst).unwrap();
    w.set_camera_calibration(1, &alias).unwrap();
    let file = w.write().unwrap();
    assert_eq!(
        ImageIndex::parse(&file)
            .unwrap()
            .camera_calibration(1)
            .unwrap(),
        alias
    );
}
