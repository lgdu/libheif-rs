// SPDX-License-Identifier: LGPL-3.0-or-later
//! Isolated Grid diagnostic. Never score these instrumented runs.
use std::io::{self, Write};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().collect();
    let data = std::fs::read(&args[1])?;
    let threads = args[2].parse()?;
    let (image, s) = heif_heic::bench::profile_grid_rgb8(&data, threads)?;
    assert!(s.workers > 0 && s.workers <= threads as usize);
    assert!(s.tiles >= s.workers && s.direct <= s.tiles);
    assert!(s.codec_ns > 0 && s.rgb_ns > 0);
    println!(
        "{} {} {} {} {} {} {}",
        s.tiles, s.workers, s.direct, s.wall_ns, s.codec_ns, s.rgb_ns, s.copy_ns
    );
    if args.len() == 4 {
        io::stdout().lock().write_all(&image.rgb)?;
    }
    Ok(())
}
