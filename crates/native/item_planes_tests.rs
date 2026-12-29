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
