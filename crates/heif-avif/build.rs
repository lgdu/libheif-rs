// SPDX-License-Identifier: LGPL-3.0-or-later
#[path = "../native/build.rs"]
mod native;

fn main() {
    native::init();
    native::build("dav1d", "bridge");
    if std::env::var_os("CARGO_FEATURE_ENCODE").is_some() {
        native::build("aom", "aom");
    }
}
