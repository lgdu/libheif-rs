// SPDX-License-Identifier: LGPL-3.0-or-later
//! Single-CPU diagnostics only. Never use this worker to score time or RSS.
use std::{
    env, fs,
    io::{self, Write},
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = env::args().skip(1).collect::<Vec<_>>();
    let input = fs::read(args.first().ok_or("file")?)?;
    let (image, s) = heif_avif::bench::profile_rgb8(&input)?;
    println!(
        "{} {} {} {} {} {} {} {}",
        image.width,
        image.height,
        image.rgb.len(),
        s.pictures,
        s.wall_ns,
        s.cpu_ns,
        s.dav1d_ns,
        s.pixels_ns
    );
    if args.get(1).is_some_and(|s| s == "verify") {
        io::stdout().lock().write_all(&image.rgb)?;
    }
    Ok(())
}
