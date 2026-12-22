// SPDX-License-Identifier: LGPL-3.0-or-later
//! Isolated Linux worker. Only the synchronous decoder call can allocate
//! while heap tracking is active. The native codec uses its own allocator.
use super::bench;
use std::{
    env,
    io::{self, Read, Write},
};
#[path = "rust_meter.rs"]
mod meter;

fn worker() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args().skip(1);
    let mode = args.next().ok_or("missing mode")?;
    if mode == "info" {
        println!(
            "{}\t{}\t{}",
            bench::version(),
            bench::color_kernel(),
            env!("HEIF_RUSTC")
        );
        return Ok(());
    }
    if !matches!(
        mode.as_str(),
        "time" | "heap" | "verify420" | "verify-native"
    ) {
        return Err("invalid worker mode".into());
    }
    let threads = args.next().ok_or("missing threads")?.parse()?;
    let emit = args.next().as_deref() == Some("emit");
    let mut input = Vec::new();
    io::stdin().lock().read_to_end(&mut input)?;
    let mut stats = bench::Timing::default();
    let timer = (mode == "time").then_some(&mut stats);
    let planar = matches!(mode.as_str(), "verify420" | "verify-native");
    let heap = mode == "heap";
    let (result, elapsed) = meter::measure(heap, || bench::decode(&input, threads, planar, timer));
    let frame = result?;
    if mode == "verify420" && frame.format != heif_pixels::Format::I420 {
        return Err("expected 8-bit I420".into());
    }
    let (peak, count) = meter::stats(heap, &frame.bytes)?;
    if emit {
        let mut out = io::stdout().lock();
        if planar {
            out.write_all(&frame.color.primaries.to_be_bytes())?;
            out.write_all(&frame.color.transfer.to_be_bytes())?;
            out.write_all(&frame.color.matrix.to_be_bytes())?;
            out.write_all(&[u8::from(frame.color.full_range)])?;
            if mode == "verify-native" {
                out.write_all(&[
                    frame.format.bit_depth(),
                    u8::from(frame.format == heif_pixels::Format::I444),
                ])?;
            }
        }
        out.write_all(&frame.bytes)?;
    } else {
        println!(
            "{} {} {} {} {} {} {} {}",
            frame.width,
            frame.height,
            frame.bytes.len(),
            elapsed,
            stats.ns,
            stats.calls,
            peak,
            count
        );
    }
    Ok(())
}

pub fn run() {
    if let Err(e) = worker() {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
