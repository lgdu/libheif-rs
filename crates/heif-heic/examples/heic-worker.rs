// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_heic::bench;

#[path = "../../../benchmarks/libheif/rust_worker.rs"]
mod worker;

fn main() {
    worker::run();
}
