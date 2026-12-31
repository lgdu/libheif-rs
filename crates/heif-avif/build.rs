// SPDX-License-Identifier: LGPL-3.0-or-later
#[path = "../native/build.rs"]
mod native;

fn main() {
    native::init();
    // The browser static archive links its Wasm codecs at the final em++ step.
    // Host pkg-config results and native C adapters cannot be used here.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("emscripten") {
        return;
    }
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
