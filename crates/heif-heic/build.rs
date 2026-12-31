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
    if std::env::var_os("CARGO_FEATURE_KVAZAAR").is_some() {
        native::build_encoder("kvazaar", "kvazaar");
    }
    native::link("libde265 >= 1.0.7", "de265");
    if std::env::var_os("CARGO_FEATURE_OPPO").is_some() {
        native::link("libturbojpeg >= 2.0", "turbojpeg");
    }
    if std::env::var_os("CARGO_FEATURE_ENCODE").is_some() {
        native::build("x265", "x265");
    }
}
