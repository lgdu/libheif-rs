// SPDX-License-Identifier: LGPL-3.0-or-later
#![cfg(feature = "encode")]

use heif_avif as codec;

const CONTAINER: &str = "avif";
include!("../../../tools/compatibility/alpha.rs");

include!("../../../tools/compatibility/owned_alpha.rs");

// Direct I420 (including padded chroma), unsupported layout and odd
// edges. The two-thread control always uses dav1d's own allocator.
fn owned_cases() -> impl IntoIterator<Item = (Format, u32, u32, EncodeMode)> {
    [
        (I420p10, 640, 360, EncodeMode::Lossy(80)),
        (I420p12, 512, 256, EncodeMode::Lossless),
        (I444p12, 161, 97, EncodeMode::Lossless),
        (I420p10, 129, 97, EncodeMode::Lossless),
    ]
}
