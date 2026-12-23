// SPDX-License-Identifier: LGPL-3.0-or-later
//! Write paired AVIF fixtures for the independent libheif check.
#[path = "../../crates/heif-avif/tests/common/alpha.rs"]
mod alpha;
use heif_avif::HdrTransfer;
use std::{env, fs, io, path::PathBuf};

fn main() -> io::Result<()> {
    let out = PathBuf::from(env::args_os().nth(1).expect("expected output directory"));
    fs::create_dir_all(&out)?;
    for depth in [8, 10, 12] {
        for (name, [_, straight, prem]) in [
            ("sdr", alpha::fixtures(false, depth)),
            ("pq", alpha::fixtures(true, depth)),
            (
                "hlg",
                alpha::fixtures_with_transfer(Some(HdrTransfer::Hlg), depth),
            ),
        ] {
            for (mode, file) in [("straight", straight), ("prem", prem)] {
                fs::write(out.join(format!("{name}-{depth}-{mode}.avif")), file)?;
            }
        }
    }
    Ok(())
}
