// SPDX-License-Identifier: LGPL-3.0-or-later
use std::{
    env, fs,
    io::{self, Write},
    time::Instant,
};
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args().collect();
    let threads = args[1].parse()?;
    let input = fs::read("/dev/stdin")?;
    let start = Instant::now();
    match args[2].as_str() {
        "rgb" => io::stdout()
            .lock()
            .write_all(&heif_heic::decode_with_threads(&input, threads)?.rgb)?,
        "map" => {
            let g = heif_heic::decode_gain_map_with_threads(&input, threads)?;
            eprintln!(
                "{} {} {:.9}",
                g.width,
                g.height,
                g.headroom.ok_or("missing headroom")?
            );
            io::stdout().lock().write_all(&g.samples)?;
        }
        "time" | "hdr" => {
            let img = heif_heic::decode_hdr_with_threads(&input, threads)?;
            let ns = start.elapsed().as_nanos();
            if args[2] == "hdr" {
                io::stdout().lock().write_all(&img.rgb16_le)?;
            } else {
                println!("{} {} {} {}", img.width, img.height, img.rgb16_le.len(), ns);
            }
        }
        _ => return Err("invalid mode".into()),
    }
    Ok(())
}
