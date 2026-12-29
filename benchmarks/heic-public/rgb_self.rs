// SPDX-License-Identifier: LGPL-3.0-or-later
//! Relink the existing, uninstrumented Rust adapter with an API clock.
use std::{
    env, fs,
    hint::black_box,
    io::{self, Write},
};

unsafe extern "C" {
    #[cfg_attr(heic, link_name = "heic_meter_begin")]
    #[cfg_attr(not(heic), link_name = "avif_meter_begin")]
    fn meter_begin();
    #[cfg_attr(heic, link_name = "heic_meter_finish")]
    #[cfg_attr(not(heic), link_name = "avif_meter_finish")]
    fn meter_finish();
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args().skip(1);
    let bytes = fs::read(args.next().ok_or("file")?)?;
    let threads = args.next().ok_or("threads")?.parse()?;
    let mode = args.next().ok_or("mode")?;
    // SAFETY: the meter is used in one process for one synchronous decode.
    unsafe { meter_begin() };
    let image = adapter::decode_with_threads(&bytes, threads)?;
    // SAFETY: decode joins all of its picture workers before returning.
    unsafe { meter_finish() };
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
