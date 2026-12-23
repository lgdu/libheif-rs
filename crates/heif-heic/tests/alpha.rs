// SPDX-License-Identifier: LGPL-3.0-or-later
#![cfg(feature = "encode")]

use heif_heic as codec;

const CONTAINER: &str = "heic";
include!("../../../tools/compatibility/alpha.rs");

include!("../../../tools/compatibility/owned_alpha.rs");

// Exercise tight and padded rows, both SAO modes and native fallback
// for a disproportionate amount of padding.
fn owned_cases() -> impl IntoIterator<Item = (Format, u32, u32, EncodeMode)> {
    [
        (I420p10, 160, 96, EncodeMode::Lossy(80)),
        (I400p10, 160, 96, EncodeMode::Lossless),
        (I422p12, 161, 97, EncodeMode::Lossy(80)),
        (I444p12, 161, 97, EncodeMode::Lossless),
        (I420p10, 65, 67, EncodeMode::Lossless),
    ]
}
