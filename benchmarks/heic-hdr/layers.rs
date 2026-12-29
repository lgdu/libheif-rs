// SPDX-License-Identifier: LGPL-3.0-or-later
//! Diagnostic binary. Reuse the same HEIC rlib as the full Apple HDR worker.
use std::{
    env, fs,
    hint::black_box,
    io::{self, Write},
};

unsafe extern "C" {
    fn heic_meter_begin();
    fn heic_meter_finish();
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args().collect();
    let threads = args[1].parse()?;
    let input = fs::read("/dev/stdin")?;
    // SAFETY: the clock is linked into this single-use diagnostic only.
    unsafe { heic_meter_begin() };
    let rgb = adapter::decode_with_threads(&input, threads)?;
    let map = adapter::decode_gain_map_with_threads(&input, threads)?;
    // SAFETY: all contexts and tile workers have finished.
    unsafe { heic_meter_finish() };
    match args[2].as_str() {
        "hdr" => {
            let mut out = io::stdout().lock();
            out.write_all(&map.samples)?;
            out.write_all(&rgb.rgb)?;
        }
        "time" => {
            black_box((rgb, map));
        }
        _ => return Err("expected hdr|time for layer checks".into()),
    }
    Ok(())
}
