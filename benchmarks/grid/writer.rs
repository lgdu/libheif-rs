// SPDX-License-Identifier: LGPL-3.0-or-later
//! Reuse the same compressed slots for each order of grid and child transforms.
use heif_core::GridTransform;
use std::fs;

pub fn variants(encode: impl Fn(&[GridTransform], &[&[GridTransform]]) -> Vec<u8>) {
    use GridTransform::{CleanAperture, Crop, Mirror, Rotate};
    let crop = Crop {
        left: 6,
        top: 2,
        width: 160,
        height: 154,
    };
    fs::write(
        "crop-rotate.heif",
        encode(&[crop, Rotate(3), Mirror(1)], &[]),
    )
    .unwrap();

    // After rotation 166 by 172 with offsets -3/2 and +1/2.
    // libheif truncates the horizontal origin and rounds the vertical one.
    let mut payload = [0; 32];
    let values = [156i32, 1, 162, 1, -3, 2, 1, 2];
    for (word, n) in payload.chunks_exact_mut(4).zip(values) {
        word.copy_from_slice(&n.to_be_bytes());
    }
    fs::write(
        "rotate-clap.heif",
        encode(&[Rotate(1), CleanAperture(payload)], &[]),
    )
    .unwrap();

    fs::write(
        "child-mixed.heif",
        encode(&[], &[&[Mirror(1)], &[Rotate(2)], &[Mirror(0)], &[]]),
    )
    .unwrap();

    let child = Crop {
        left: 2,
        top: 4,
        width: 88,
        height: 88,
    };
    let tiles: &[&[GridTransform]] = &[
        &[child, Rotate(1)],
        &[Rotate(3), child],
        &[child, Rotate(3)],
        &[Rotate(1), child],
    ];
    fs::write("child-crop-rotate.heif", encode(&[], tiles)).unwrap();
    let window = Crop {
        left: 4,
        top: 6,
        width: 160,
        height: 154,
    };
    fs::write(
        "combined.heif",
        encode(&[Mirror(0), window, Rotate(1)], tiles),
    )
    .unwrap();
}
