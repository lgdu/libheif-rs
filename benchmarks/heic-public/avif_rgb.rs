// SPDX-License-Identifier: LGPL-3.0-or-later
//! Compare resident input to interleaved RGB8, independently of the HEVC worker.
use std::{
    env, fs,
    io::{self, Write},
    time::Instant,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args().skip(1);
    let bytes = fs::read(args.next().ok_or("file")?)?;
    let threads = args.next().ok_or("threads")?.parse()?;
    let mode = args.next().ok_or("mode")?;
    let now = Instant::now();
    let image = heif_avif::decode_with_threads(&bytes, threads)?;
    let elapsed = now.elapsed().as_nanos();
    let (w, h) = (image.width, image.height);
    match mode.as_str() {
        "rgb8" => {
            println!("{w} {h} 8");
            io::stdout().lock().write_all(&image.rgb)?;
        }
        "time-rgb8" => println!("{w} {h} {} {elapsed}", image.rgb.len()),
        _ => return Err("unknown mode".into()),
    }
    Ok(())
}
