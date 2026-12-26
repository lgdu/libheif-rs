// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_avif as codec;
#[path = "../../native/component_descriptions.rs"]
mod descriptions;

#[test]
#[ignore = "requires LIBHEIF_TESTS"]
fn upstream_unc_avif_444() {
    descriptions::check(
        "simple_osm_tile_meta.avif",
        3,
        false,
        (256, 256),
        (256, 256),
    );
}

#[test]
#[ignore = "requires LIBHEIF_TESTS"]
fn upstream_unc_avif_alpha() {
    descriptions::check(
        "simple_osm_tile_alpha.avif",
        3,
        true,
        (256, 256),
        (256, 256),
    );
}
