// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_heic as codec;
#[path = "../../native/component_descriptions.rs"]
mod descriptions;

#[test]
#[ignore = "requires LIBHEIF_TESTS"]
fn upstream_unc_lightning_hevc_420() {
    descriptions::check("lightning_mini.heif", 1, false, (256, 256), (256, 256));
}

#[test]
#[ignore = "requires LIBHEIF_TESTS"]
fn upstream_unc_rainbow_heic_clap() {
    descriptions::check("rainbow-451x461.heic", 1, false, (452, 462), (451, 461));
}

#[test]
#[ignore = "requires LIBHEIF_TESTS"]
fn upstream_unc_heic_alpha() {
    descriptions::check("with-alpha-512x512.heic", 1, true, (512, 512), (512, 512));
}
