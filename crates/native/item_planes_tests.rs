// SPDX-License-Identifier: LGPL-3.0-or-later
//! Strict visitors used by the C adapter must preserve the decoded signal.
use super::{all_layouts, decode_planar};
#[cfg(heif_av1)]
use heif_avif as adapter;
use heif_core::{Nclx, PrimaryItem};
#[cfg(not(heif_av1))]
use heif_heic as adapter;
use heif_pixels::{GridProgress, ItemPlaneOptions};
use std::sync::Mutex;

#[derive(Default)]
struct Signals(Mutex<Vec<Nclx>>);

impl GridProgress for Signals {
    fn workers(&self) -> u32 {
        0
    }
    fn has_progress(&self) -> bool {
        false
    }
    fn start(&self, _: usize) {
        unreachable!()
    }
    fn advance(&self, _: usize) {
        unreachable!()
    }
    fn cancel(&self) -> bool {
        false
    }
    fn end(&self) {
        unreachable!()
    }
    fn wants_signal(&self) -> bool {
        true
    }
    fn color_signal(&self, value: Nclx) {
        self.0.lock().unwrap().push(value);
    }
}

#[test]
fn strict_opaque_planes_match_all_depths_and_crops() {
    for data in all_layouts() {
        let item = PrimaryItem::parse(&data).unwrap();
        let owned = decode_planar(&data).unwrap();
        let signals = Signals::default();
        let mut options = ItemPlaneOptions {
            strict: true,
            ..Default::default()
        };
        for ignore in [false, true] {
            options.ignore_transformations = ignore;
            let image = adapter::with_item_planes_observed(
                &data,
                item.id,
                1,
                options,
                &signals,
                |color, alpha, prem| {
                    assert!(alpha.is_none() && !prem);
                    color.to_planar().unwrap()
                },
            )
            .unwrap();
            if ignore {
                assert_eq!((image.width, image.height), (item.width, item.height));
            } else {
                assert_eq!((image.width, image.height), (owned.width, owned.height));
                assert_eq!(image.bytes, owned.bytes);
            }
            assert_eq!(image.format, owned.format);
            assert_eq!(image.source_color, owned.source_color);
        }
        let recorded = signals.0.into_inner().unwrap();
        assert_eq!(recorded.len(), 2);
        assert_eq!(recorded[0], recorded[1]);
        assert_eq!(
            heif_pixels::source_color(item.color, recorded[0]),
            owned.source_color
        );
    }
}

#[test]
fn explicit_zero_turn_does_not_hide_a_mirror_or_invalid_rotation() {
    use heif_core::{GridTransform::*, ImageIndex, Orientation, mux_image_with_transforms};
    let (width, height) = (96, 64);
    let rgb = (0..3 * width * height)
        .map(|i| (i * 29 + i / 57) as u8)
        .collect::<Vec<_>>();
    let source = adapter::encode(&rgb, width, height, 85).unwrap();
    let normal = decode_planar(&source).unwrap();
    let mut zero = mux_image_with_transforms(&source, None, false, &[Rotate(0)]).unwrap();
    let index = ImageIndex::parse(&zero).unwrap();
    let id = index.primary_id();
    assert_eq!(
        index.coded_transforms(id).unwrap().0,
        [Orientation::Rotate(0)]
    );
    let visit = |file: &[u8]| {
        adapter::with_item_planes_observed(
            file,
            id,
            1,
            ItemPlaneOptions {
                strict: true,
                ..Default::default()
            },
            &Signals::default(),
            |view, _, _| view.to_planar().unwrap(),
        )
    };
    let decoded = visit(&zero).unwrap();
    assert_eq!(normal.bytes, decoded.bytes);
    assert_eq!(normal.source_color, decoded.source_color);
    let mirror = mux_image_with_transforms(&source, None, false, &[Mirror(1)]).unwrap();
    let both = mux_image_with_transforms(&source, None, false, &[Rotate(0), Mirror(1)]).unwrap();
    let flipped = visit(&both).unwrap();
    assert_ne!(flipped.bytes, normal.bytes);
    assert_eq!(flipped.bytes, visit(&mirror).unwrap().bytes);
    let angle = zero.windows(4).position(|s| s == b"irot").unwrap() + 4;
    zero[angle] = 4;
    assert!(visit(&zero).is_err());
}

#[cfg(not(heif_av1))]
#[test]
fn compact_rgb8_preserves_strict_signals_and_uses_display_coordinates() {
    use heif_core::{GridTransform::*, ImageIndex, mux_image_with_transforms};
    let (width, height) = (512, 384);
    let rgb = (0..3 * width * height)
        .map(|i| (i * 17 + i / 23) as u8)
        .collect::<Vec<_>>();
    let source = adapter::encode(&rgb, width, height, 85).unwrap();
    let crop = Crop {
        left: 12,
        top: 8,
        width: 451,
        height: 257,
    };
    let strict = ItemPlaneOptions {
        strict: true,
        ..Default::default()
    };
    for operations in [
        vec![Rotate(1)],
        vec![Rotate(3)],
        vec![Rotate(1), Mirror(0)],
        vec![Rotate(3), Mirror(0)],
        vec![crop],
        vec![Rotate(0), crop],
    ] {
        let file = mux_image_with_transforms(&source, None, false, &operations).unwrap();
        let id = ImageIndex::parse(&file).unwrap().primary_id();
        let signals = Signals::default();
        let expected = adapter::with_item_planes_observed(
            &file,
            id,
            1,
            strict,
            &signals,
            |view, mask, prem| {
                assert!(mask.is_none() && !prem);
                view.to_avif_rgb8().unwrap()
            },
        )
        .unwrap();
        for threads in [1, 2] {
            let image =
                adapter::decode_transformed_rgb8_observed(&file, id, threads, strict, &signals)
                    .unwrap()
                    .expect("compact path");
            assert_eq!(
                (image.width, image.height),
                (expected.width, expected.height)
            );
            assert!(
                image.rgb == expected.rgb,
                "{operations:?} at {threads} threads"
            );
            let rust = adapter::decode_with_threads(&file, threads).unwrap();
            assert!(
                rust.rgb == expected.rgb,
                "{operations:?} at {threads} threads"
            );
        }
        let raw = ItemPlaneOptions {
            ignore_transformations: true,
            ..strict
        };
        assert!(
            adapter::decode_transformed_rgb8_observed(&file, id, 1, raw, &signals)
                .unwrap()
                .is_none()
        );
        let observed = signals.0.into_inner().unwrap();
        assert_eq!(observed.len(), 3);
        assert!(observed.iter().all(|signal| signal == &observed[0]));
    }
    // Crops through a chroma sample, an intermediate crop, and a half
    // turn all have their own planar rules.
    for operations in [
        vec![Crop {
            left: 1,
            top: 0,
            width: 451,
            height: 257,
        }],
        vec![crop, Rotate(1)],
        vec![Rotate(2)],
    ] {
        let file = mux_image_with_transforms(&source, None, false, &operations).unwrap();
        let id = ImageIndex::parse(&file).unwrap().primary_id();
        let signals = Signals::default();
        assert!(
            adapter::decode_transformed_rgb8_observed(&file, id, 1, strict, &signals)
                .unwrap()
                .is_none()
        );
        assert!(signals.0.into_inner().unwrap().is_empty());
    }
}

#[test]
fn strict_direct_grid_matches_plane_visitor_and_defers_chroma_phase_changes() {
    use heif_core::{GridTransform, GridView, ImageIndex, mux_grid_with_transforms};
    let rgb = (0..128 * 128 * 3)
        .map(|i| (i * 31 + i / 49) as u8)
        .collect::<Vec<_>>();
    let tile = adapter::encode(&rgb, 128, 128, 90).unwrap();
    let tiles = [tile.as_slice(); 2];
    let turn = [GridTransform::Rotate(1)];
    let crop = [GridTransform::Crop {
        left: 0,
        top: 0,
        width: 202,
        height: 80,
    }];
    for (size, canvas, direct) in [
        ((242, 128), &[][..], true),
        ((242, 124), &turn[..], true),
        // MIAF forbids odd display dimensions for AV1 4:2:0 grids.
        #[cfg(not(heif_av1))]
        ((241, 123), &[][..], true),
        #[cfg(not(heif_av1))]
        ((241, 123), &turn[..], false),
        ((242, 128), &crop[..], false),
    ] {
        let view = GridView {
            size,
            canvas,
            tiles: &[],
        };
        let file = mux_grid_with_transforms(&tiles, view, None).unwrap();
        let id = ImageIndex::parse(&file).unwrap().primary_id();
        let reference = adapter::with_item_planes_observed(
            &file,
            id,
            1,
            ItemPlaneOptions {
                strict: true,
                ..Default::default()
            },
            &Signals::default(),
            |planes, _, _| planes.to_avif_rgb8().unwrap(),
        )
        .unwrap();
        for workers in [1, 2] {
            let decoded = adapter::decode_strict_grid_rgb8(&file, id, workers).unwrap();
            assert_eq!(decoded.is_some(), direct);
            if let Some(image) = decoded {
                assert_eq!(
                    (image.width, image.height),
                    (reference.width, reference.height)
                );
                assert_eq!(image.source_color, reference.source_color);
                assert!(image.rgb == reference.rgb);
            }
        }
    }
}

#[test]
fn original_signal_is_seen_before_autocorrection_and_container_override() {
    #[cfg(heif_av1)]
    let mut data = super::i420p10();
    #[cfg(not(heif_av1))]
    let mut data = super::fixture10();
    let start = data.windows(4).position(|s| s == b"nclx").unwrap() + 4;
    data[start..start + 7].copy_from_slice(&[0, 9, 0, 16, 0, 9, 0]);
    let item = PrimaryItem::parse(&data).unwrap();
    let signals = Signals::default();
    for autocorrect in [false, true] {
        let profile = adapter::with_item_planes_observed(
            &data,
            item.id,
            1,
            ItemPlaneOptions {
                strict: true,
                autocorrect,
                ignore_transformations: false,
            },
            &signals,
            |view, _, _| view.source_color(),
        )
        .unwrap();
        let signal = signals.0.lock().unwrap()[0];
        let mut expected = item.color.unwrap();
        expected.full_range |= autocorrect && signal.full_range;
        assert_eq!(profile, expected);
        assert_ne!(profile, signal);
    }
    let observed = signals.0.into_inner().unwrap();
    assert_eq!(observed.len(), 2);
    assert_eq!(observed[0], observed[1]);
}
