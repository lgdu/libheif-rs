// SPDX-License-Identifier: LGPL-3.0-or-later
#[path = "../native/build.rs"]
mod native;

fn main() {
    native::init();
    println!("cargo:rerun-if-changed=src/av1_parameters.h");
    if std::env::var_os("CARGO_FEATURE_RAV1E").is_some() {
        native::build_encoder("rav1e", "rav1e");
    }
    if std::env::var_os("CARGO_FEATURE_SVT").is_some() {
        native::build_encoder("SvtAv1Enc", "svt");
    }
    native::build("dav1d", "bridge");
    if std::env::var_os("CARGO_FEATURE_ENCODE").is_some() {
        native::build("aom", "aom");
    }
}
