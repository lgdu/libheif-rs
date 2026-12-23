// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_heic as codec;

#[path = "../../../benchmarks/libheif/rust_index.rs"]
mod worker;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    worker::run("heic")
}
