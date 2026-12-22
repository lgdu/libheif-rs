// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_heic::{EncodeError, bench};

#[path = "../../../benchmarks/libheif/rust_encode_worker.rs"]
mod worker;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    worker::run(Some(worker::InPlace {
        capacity: bench::planar_input_capacity,
        encode: bench::encode_planar_in_place,
    }))
}
