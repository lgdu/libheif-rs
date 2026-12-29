// SPDX-License-Identifier: LGPL-3.0-or-later
//! Public Rust equivalents of the reference's two decoded layers.
//! Charge all repeated container parsing. Exclude file and output I/O.
use heif_avif as decoder;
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
    let args: Vec<_> = env::args().collect();
    if args.len() != 8 {
        return Err("threads alpha gain_id sets base_depth gain_depth pixels|time".into());
    }
    let threads = args[1].parse()?;
    let alpha = args[2].parse::<u8>()? == 1;
    // The public Rust gain API resolves the gain ID from the tmap itself.
    let sets = args[4].parse::<u8>()?;
    let depth = args[5].parse::<u8>()?;
    let gain_depth = args[6].parse::<u8>()?;
    let input = fs::read("/dev/stdin")?;

    // SAFETY: one synchronous pair of decodes in a fresh diagnostic process.
    unsafe { avif_meter_begin() };
    let rgb = match (alpha, depth) {
        (true, 10) => {
            decoder::decode_wide_rgba_with_threads(&input, decoder::WideFormat::RgbaLe, threads)?
                .0
                .bytes
        }
        (false, 10) => {
            decoder::decode_wide_with_threads(&input, decoder::WideFormat::RgbLe, threads)?.bytes
        }
        (false, 8) => decoder::decode_with_threads(&input, threads)?.rgb,
        _ => return Err("unexpected base".into()),
    };
    let map = match (sets, gain_depth) {
        (3, 10) => decoder::decode_iso_gain_map_rgb10_with_threads(&input, threads)?.rgb10_le,
        (3, 8) => decoder::decode_iso_gain_map_rgb_with_threads(&input, threads)?.rgb,
        (1, 8) => decoder::decode_iso_gain_map_with_threads(&input, threads)?.samples,
        _ => return Err("unexpected gain format".into()),
    };
    // SAFETY: all grid workers and decoder contexts have returned.
    unsafe { avif_meter_finish() };
    match args[7].as_str() {
        "pixels" => {
            let mut out = io::stdout().lock();
            out.write_all(&rgb)?;
            out.write_all(&map)?;
        }
        "time" => {
            black_box((rgb, map));
        }
        _ => return Err("invalid mode".into()),
    }
    Ok(())
}
