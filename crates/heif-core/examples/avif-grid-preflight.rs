// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_core::{ImageIndex, ItemError};
fn main() {
    for path in std::env::args_os().skip(1) {
        let data = std::fs::read(path).unwrap();
        let index = ImageIndex::parse(&data).unwrap();
        let status = match index.preflight_avif_grid() {
            Ok(_) => "exact",
            Err(ItemError::Unsupported("AVIF still brand")) => "brand",
            Err(ItemError::Unsupported("AVIF grid alpha format")) => "depth",
            Err(ItemError::Invalid("AVIF grid chroma alignment")) => "alignment",
            Err(ItemError::Invalid(
                "inconsistent grid tiles" | "grid tile coverage" | "AVIF grid tile size",
            )) => "short",
            Err(e) => panic!("{e:?}"),
        };
        println!("{status}");
    }
}
