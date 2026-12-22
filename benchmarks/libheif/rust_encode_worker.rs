// SPDX-License-Identifier: LGPL-3.0-or-later
use super::bench;
use heif_pixels::{EncodeMode, Format};
use std::{
    env,
    io::{self, Read, Write},
};
#[path = "rust_meter.rs"]
mod meter;

enum Request {
    Rgb(u8),
    RgbLossless,
    Planar(Format, EncodeMode),
}

fn parse_request(input: &str, quality: u8) -> Result<Request, &'static str> {
    if input == "rgb-lossless" {
        return Ok(Request::RgbLossless);
    }
    let (name, mode) = match input.strip_suffix("-lossless") {
        Some(name) => (name, EncodeMode::Lossless),
        None => (input, EncodeMode::Lossy(quality)),
    };
    // Older callers used unprefixed names for the two original 4:2:0 formats.
    let format = match name.strip_prefix("native-") {
        Some(name) => name,
        None if matches!(name, "yuv420p" | "yuv420p10le") => name,
        None => return Err("invalid input mode"),
    };
    let format = match format {
        "gray" => Format::I400,
        "gray10le" => Format::I400p10,
        "yuv420p" => Format::I420,
        "yuv420p10le" => Format::I420p10,
        "yuv422p" => Format::I422,
        "yuv422p10le" => Format::I422p10,
        "yuv444p" => Format::I444,
        "yuv444p10le" => Format::I444p10,
        _ => return Err("invalid native format"),
    };
    Ok(Request::Planar(format, mode))
}

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args().skip(1).peekable();
    let mode = args.next().ok_or("missing mode")?;
    if mode == "info" {
        println!(
            "{}\t{}\t{}",
            bench::encoder_version(),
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
    let request = match args.peek().map(String::as_str) {
        Some("emit") | None => Request::Rgb(quality),
        _ => parse_request(&args.next().ok_or("missing input mode")?, quality)?,
    };
    let emit = match args.next().as_deref() {
        Some("emit") if args.next().is_none() => true,
        None => false,
        _ => return Err("invalid output mode".into()),
    };
    let mut input = Vec::new();
    io::stdin().lock().read_to_end(&mut input)?;
    let mut stats = bench::Timing::default();
    let heap = mode == "heap";
    let timer = (!heap).then_some(&mut stats);
    let (output, elapsed) = meter::measure(heap, || match request {
        Request::Rgb(q) => bench::encode(&input, width, height, q, threads, timer),
        Request::RgbLossless => bench::encode_lossless(&input, width, height, threads, timer),
        Request::Planar(format, mode) => {
            bench::encode_planar(&input, width, height, format, mode, threads, timer)
        }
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
