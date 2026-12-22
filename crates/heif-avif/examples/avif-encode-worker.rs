// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_avif::{EncodeError, bench};

#[path = "../../../benchmarks/libheif/rust_encode_worker.rs"]
mod worker;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    worker::run(None)
}
