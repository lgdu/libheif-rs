// SPDX-License-Identifier: LGPL-3.0-or-later
#[path = "../native/build.rs"]
mod native;

fn main() {
    native::init();
    native::build("libjpeg", "bridge");
}
