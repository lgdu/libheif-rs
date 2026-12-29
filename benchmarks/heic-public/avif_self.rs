// SPDX-License-Identifier: LGPL-3.0-or-later
//! Relink the existing, uninstrumented Rust adapter with the dav1d API clock.
use std::{
    env, fs,
    hint::black_box,
    io::{self, Write},
};

unsafe extern "C" {
    fn avif_meter_begin();
    fn avif_meter_finish();
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args().skip(1);
    let bytes = fs::read(args.next().ok_or("file")?)?;
    let threads = args.next().ok_or("threads")?.parse()?;
    let mode = args.next().ok_or("mode")?;
    // SAFETY: the meter is used in one process for one synchronous decode.
    unsafe { avif_meter_begin() };
    let image = heif_avif::decode_with_threads(&bytes, threads)?;
    // SAFETY: decode joins all of its picture workers before returning.
    unsafe { avif_meter_finish() };
    let (w, h) = (image.width, image.height);
    if mode == "rgb8" {
        println!("{w} {h} 8");
        io::stdout().lock().write_all(&image.rgb)?;
    } else {
        println!("{w} {h} {} 0", image.rgb.len());
        black_box(image);
    }
    Ok(())
}
