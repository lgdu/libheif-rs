// SPDX-License-Identifier: LGPL-3.0-or-later
//! Isolated Linux worker. Only the synchronous decoder call can allocate
//! while heap tracking is active. The native codec uses its own allocator.
use super::bench;
use heif_core::Nclx;
use heif_pixels::{Format, PlaneView, WideFormat};
use std::{
    env,
    io::{self, Read, Write},
};
#[path = "rust_meter.rs"]
mod meter;

fn write_header(out: &mut impl Write, color: Nclx, format: Option<Format>) -> io::Result<()> {
    out.write_all(&color.primaries.to_be_bytes())?;
    out.write_all(&color.transfer.to_be_bytes())?;
    out.write_all(&color.matrix.to_be_bytes())?;
    out.write_all(&[u8::from(color.full_range)])?;
    if let Some(format) = format {
        let layout = match format {
            Format::I420 | Format::I420p10 | Format::I420p12 => 0,
            Format::I444 | Format::I444p10 | Format::I444p12 => 1,
            Format::I422 | Format::I422p10 | Format::I422p12 => 2,
            Format::I400 | Format::I400p10 | Format::I400p12 => 3,
        };
        out.write_all(&[format.bit_depth(), layout])?;
    }
    Ok(())
}

// Verification runs separately. Read each row while the native frame is live.
fn emit_borrowed(view: PlaneView<'_>, header: bool) -> io::Result<()> {
    let mut out = io::BufWriter::new(io::stdout().lock());
    let format = view.format();
    if header {
        write_header(&mut out, view.source_color(), Some(format))?;
    }
    for plane in 0..format.plane_count() {
        let (_, height) = view.dimensions(plane).ok_or(io::ErrorKind::InvalidData)?;
        for y in 0..height {
            let row = view.row(plane, y).ok_or(io::ErrorKind::InvalidData)?;
            if cfg!(target_endian = "big") && format.bytes_per_sample() == 2 {
                for word in row.chunks_exact(2) {
                    out.write_all(&[word[1], word[0]])?;
                }
            } else {
                out.write_all(row)?;
            }
        }
    }
    out.flush()
}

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
    let wide = match mode.split_once('-') {
        Some(("time" | "heap", "rgb-le")) => Some(WideFormat::RgbLe),
        Some(("time" | "heap", "rgb-be")) => Some(WideFormat::RgbBe),
        Some(("time" | "heap", "rgba-le")) => Some(WideFormat::RgbaLe),
        Some(("time" | "heap", "rgba-be")) => Some(WideFormat::RgbaBe),
        _ => None,
    };
    let (timed, heap) = match mode.as_str() {
        _ if wide.is_some() => (mode.starts_with("time-"), mode.starts_with("heap-")),
        "time"
        | "time-alpha-planar-into"
        | "time-alpha-planar"
        | "time-alpha-borrowed"
        | "time-rgba"
        | "time-planar"
        | "time-borrowed"
        | "time-planar-into" => (true, false),
        "heap"
        | "heap-alpha-planar-into"
        | "heap-alpha-planar"
        | "heap-alpha-borrowed"
        | "heap-rgba"
        | "heap-planar"
        | "heap-borrowed"
        | "heap-planar-into" => (false, true),
        "verify420" | "verify-native" | "verify-rgb" | "verify-borrowed" | "verify-planar-into" => {
            (false, false)
        }
        _ => return Err("invalid worker mode".into()),
    };
    let threads = args.next().ok_or("missing threads")?.parse()?;
    let destination_size = if mode.ends_with("-planar-into") {
        Some(args.next().ok_or("missing output size")?.parse::<usize>()?)
    } else {
        None
    };
    let color_size = if mode.ends_with("-alpha-planar-into") {
        Some(args.next().ok_or("missing color size")?.parse::<usize>()?)
    } else {
        None
    };
    let emit = match args.next().as_deref() {
        Some("emit") if args.next().is_none() => true,
        None => false,
        _ => return Err("invalid output mode".into()),
    };
    let mut input = Vec::new();
    io::stdin().lock().read_to_end(&mut input)?;
    let mut stats = bench::Timing::default();
    let timer = timed.then_some(&mut stats);
    if let Some(size) = destination_size {
        let color_len = color_size.unwrap_or(size);
        let (mut buffer, setup_ns) = meter::caller_buffer(color_len)?;
        let (mut alpha, alpha_setup) = if color_size.is_some() {
            meter::caller_buffer(size.checked_sub(color_len).ok_or("invalid color size")?)?
        } else {
            (Vec::new(), 0)
        };
        let setup_ns = setup_ns + alpha_setup;
        let (result, elapsed) = meter::measure(heap, || {
            if color_size.is_some() {
                bench::decode_planar_with_alpha_into(
                    &input,
                    &mut buffer,
                    &mut alpha,
                    threads,
                    timer,
                )
                .map(|(info, _)| info)
            } else {
                bench::decode_planar_into(&input, &mut buffer, threads, timer)
            }
        });
        let frame = result?;
        if frame.byte_len != color_len
            || (color_size.is_some()
                && alpha.len()
                    != frame.width as usize
                        * frame.height as usize
                        * frame.format.bytes_per_sample())
        {
            return Err("unexpected planar output length".into());
        }
        // The worker owns the resident destination before and after the call.
        let (peak, count) = meter::stats(heap, &Vec::new())?;
        if emit {
            let mut out = io::stdout().lock();
            if mode == "verify-planar-into" {
                write_header(&mut out, frame.source_color, Some(frame.format))?;
            }
            out.write_all(&buffer)?;
            out.write_all(&alpha)?;
        } else {
            std::hint::black_box((buffer.as_slice(), alpha.as_slice()));
            println!(
                "{} {} {size} {elapsed} {} {} {peak} {count} {} {setup_ns}",
                frame.width,
                frame.height,
                stats.ns,
                stats.calls,
                buffer.capacity() + alpha.capacity()
            );
        }
        return Ok(());
    }
    let (width, height, length, elapsed, peak, count) = if mode.ends_with("-alpha-planar") {
        let (result, elapsed) = meter::measure(heap, || {
            bench::decode_planar_with_alpha(&input, threads, timer)
        });
        let image = result?;
        let color = image.color;
        let length = color.bytes.len() + image.alpha.len();
        let (peak, count) =
            meter::stats_for_capacity(heap, color.bytes.capacity() + image.alpha.capacity())?;
        if emit {
            let mut out = io::stdout().lock();
            out.write_all(&color.bytes)?;
            out.write_all(&image.alpha)?;
            return Ok(());
        }
        (color.width, color.height, length, elapsed, peak, count)
    } else if mode.ends_with("-alpha-borrowed") {
        if emit {
            bench::with_decoded_alpha_planes(&input, threads, None, |color, alpha, _| {
                emit_borrowed(color, false)?;
                emit_borrowed(alpha, false)
            })??;
            return Ok(());
        }
        let (result, elapsed) = meter::measure(heap, || {
            bench::with_decoded_alpha_planes(&input, threads, timer, |color, alpha, prem| {
                let (c, a, _) = std::hint::black_box((color, alpha, prem));
                (c.width(), c.height(), c.byte_len() + a.byte_len())
            })
        });
        let (w, h, len) = result?;
        let (peak, count) = meter::stats_for_capacity(heap, 0)?;
        (w, h, len, elapsed, peak, count)
    } else if mode.ends_with("-rgba") {
        let (result, elapsed) = meter::measure(heap, || bench::decode_rgba(&input, threads, timer));
        let frame = result?;
        let (peak, count) = meter::stats(heap, &frame.rgba)?;
        if emit {
            io::stdout().lock().write_all(&frame.rgba)?;
            return Ok(());
        }
        (
            frame.width,
            frame.height,
            frame.rgba.len(),
            elapsed,
            peak,
            count,
        )
    } else if let Some(format) = wide {
        let (result, elapsed) = meter::measure(heap, || {
            bench::with_decoded_planes(&input, threads, timer, |view| {
                (
                    view.to_wide_rgb(format),
                    view.source_color(),
                    view.format().bit_depth(),
                )
            })
        });
        let (image, source_color, depth) = result?;
        let frame = image.map_err(|_| "wide conversion failed")?;
        let (peak, count) = meter::stats(heap, &frame.bytes)?;
        if frame.source_color != source_color
            || frame.bit_depth != depth.max(10)
            || frame.format != format
            || format.required_bytes(frame.width, frame.height) != Some(frame.bytes.len())
        {
            return Err("invalid wide RGB output".into());
        }
        if emit {
            io::stdout().lock().write_all(&frame.bytes)?;
            return Ok(());
        }
        (
            frame.width,
            frame.height,
            frame.bytes.len(),
            elapsed,
            peak,
            count,
        )
    } else if mode.ends_with("-borrowed") {
        if emit {
            bench::with_decoded_planes(&input, threads, None, |view| {
                emit_borrowed(view, mode == "verify-borrowed")
            })??;
            return Ok(());
        }
        let (result, elapsed) = meter::measure(heap, || {
            bench::with_decoded_planes(&input, threads, timer, |view| {
                let view = std::hint::black_box(view);
                (view.width(), view.height(), view.byte_len())
            })
        });
        let (width, height, length) = result?;
        // No owned output lives past the callback. Count any intermediate
        // allocations, including copies needed to join split extents.
        let (peak, count) = meter::stats(heap, &Vec::new())?;
        (width, height, length, elapsed, peak, count)
    } else {
        let planar = matches!(
            mode.as_str(),
            "time-planar" | "heap-planar" | "verify420" | "verify-native"
        );
        let (result, elapsed) =
            meter::measure(heap, || bench::decode(&input, threads, planar, timer));
        let frame = result?;
        if mode == "verify420" && frame.format != Format::I420 {
            return Err("expected 8-bit I420".into());
        }
        let (peak, count) = meter::stats(heap, &frame.bytes)?;
        if emit {
            let mut out = io::stdout().lock();
            if matches!(mode.as_str(), "verify420" | "verify-native") {
                write_header(
                    &mut out,
                    frame.color,
                    (mode == "verify-native").then_some(frame.format),
                )?;
            }
            out.write_all(&frame.bytes)?;
            return Ok(());
        }
        (
            frame.width,
            frame.height,
            frame.bytes.len(),
            elapsed,
            peak,
            count,
        )
    };
    println!(
        "{width} {height} {length} {elapsed} {} {} {peak} {count}",
        stats.ns, stats.calls,
    );
    Ok(())
}

pub fn run() {
    if let Err(e) = worker() {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
