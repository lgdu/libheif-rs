// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_avif::bench;
use std::{
    env,
    io::{self, Read, Write},
};
#[path = "../../../benchmarks/libheif/rust_meter.rs"]
mod meter;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args().skip(1);
    let mode = args.next().ok_or("missing mode")?;
    if mode == "info" {
        println!(
            "{}\t{}\t{}",
            bench::aom_version(),
            bench::i420_kernel(),
            env!("HEIF_RUSTC")
        );
        return Ok(());
    }
    if !matches!(mode.as_str(), "time" | "heap") {
        return Err("invalid mode".into());
    }
    let threads = args.next().ok_or("missing threads")?.parse()?;
    let width = args.next().ok_or("missing width")?.parse()?;
    let height = args.next().ok_or("missing height")?.parse()?;
    let quality = args.next().ok_or("missing quality")?.parse()?;
    let emit = args.next().as_deref() == Some("emit");
    let mut input = Vec::new();
    io::stdin().lock().read_to_end(&mut input)?;
    let mut stats = bench::Timing::default();
    let heap = mode == "heap";
    let timer = (!heap).then_some(&mut stats);
    let (output, elapsed) = meter::measure(heap, || {
        bench::encode(&input, width, height, quality, threads, timer)
    });
    let bytes = output?;
    let (peak, count) = meter::stats(heap, &bytes)?;
    if emit {
        io::stdout().lock().write_all(&bytes)?;
    } else {
        println!(
            "{width} {height} {} {elapsed} {} {} {peak} {count}",
            bytes.len(),
            stats.ns,
            stats.calls
        );
    }
    Ok(())
}
