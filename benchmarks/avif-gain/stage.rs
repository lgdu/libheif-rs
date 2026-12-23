// SPDX-License-Identifier: LGPL-3.0-or-later
//! One instrumented HDR decode per process. No image I/O inside the timer.
use std::{
    env,
    io::{self, Read, Write},
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args().skip(1);
    let alpha = match args.next().as_deref() {
        Some("rgb") => false,
        Some("rgba") => true,
        _ => return Err("expected rgb|rgba".into()),
    };
    let pixels = match args.next().as_deref() {
        None => false,
        Some("pixels") if args.next().is_none() => true,
        _ => return Err("expected optional pixels".into()),
    };
    const LIMIT: u64 = 256 << 20;
    let mut data = Vec::new();
    io::stdin().lock().take(LIMIT + 1).read_to_end(&mut data)?;
    if data.is_empty() || data.len() as u64 > LIMIT {
        return Err("expected an AVIF up to 256 MiB".into());
    }
    let (output, s) = heif_avif::bench::profile_hdr(&data, alpha)?;
    if pixels {
        io::stdout().lock().write_all(&output)?;
    } else {
        let other = s
            .wall_ns
            .checked_sub(s.dav1d_ns + s.pixels_ns + s.compose_ns)
            .ok_or("overlapping spans")?;
        println!(
            "{} {} {} {} {} {} {} {}",
            output.len(),
            s.pictures,
            s.wall_ns,
            s.cpu_ns,
            s.dav1d_ns,
            s.pixels_ns,
            s.compose_ns,
            other
        );
    }
    Ok(())
}
