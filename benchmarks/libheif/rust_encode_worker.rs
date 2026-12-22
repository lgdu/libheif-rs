// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{EncodeError, bench};
use heif_pixels::{EncodeMode, Format};
use std::{
    env,
    io::{self, Read, Write},
};
#[path = "rust_meter.rs"]
mod meter;

// HEIC needs edge replication. AVIF reads odd dimensions directly.
type EncodeInPlace = fn(
    &mut Vec<u8>,
    u32,
    u32,
    Format,
    EncodeMode,
    u32,
    Option<&mut bench::Timing>,
) -> Result<Vec<u8>, EncodeError>;

pub struct InPlace {
    pub capacity: fn(u32, u32, Format) -> Result<usize, EncodeError>,
    pub encode: EncodeInPlace,
}

#[derive(Clone, Copy)]
enum Request {
    Rgb(u8),
    RgbLossless,
    Rgba(EncodeMode),
    Planar(Format, EncodeMode),
    Alpha(Format, EncodeMode),
}

fn parse_request(input: &str, quality: u8) -> Result<Request, &'static str> {
    if input == "rgb-lossless" {
        return Ok(Request::RgbLossless);
    }
    let (name, mode) = match input.strip_suffix("-lossless") {
        Some(name) => (name, EncodeMode::Lossless),
        None => (input, EncodeMode::Lossy(quality)),
    };
    if name == "rgba" {
        return Ok(Request::Rgba(mode));
    }
    // Older callers used unprefixed names for the two original 4:2:0 formats.
    let format = match name
        .strip_prefix("native-")
        .or_else(|| name.strip_prefix("alpha-"))
    {
        Some(name) => name,
        None if matches!(name, "yuv420p" | "yuv420p10le") => name,
        None => return Err("invalid input mode"),
    };
    let format = match format {
        "gray" => Format::I400,
        "gray10le" => Format::I400p10,
        "gray12le" => Format::I400p12,
        "yuv420p" => Format::I420,
        "yuv420p10le" => Format::I420p10,
        "yuv420p12le" => Format::I420p12,
        "yuv422p" => Format::I422,
        "yuv422p10le" => Format::I422p10,
        "yuv422p12le" => Format::I422p12,
        "yuv444p" => Format::I444,
        "yuv444p10le" => Format::I444p10,
        "yuv444p12le" => Format::I444p12,
        _ => return Err("invalid native format"),
    };
    Ok(if name.starts_with("alpha-") {
        Request::Alpha(format, mode)
    } else {
        Request::Planar(format, mode)
    })
}

pub fn run(extension: Option<InPlace>) -> Result<(), Box<dyn std::error::Error>> {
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
    let in_place = mode.strip_suffix("-in-place");
    let mode = in_place.unwrap_or(&mode);
    if !matches!(mode, "time" | "heap") {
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
    let mut setup = None;
    if in_place.is_some() {
        let ext = extension.as_ref().ok_or("in-place not supported")?;
        let Request::Planar(format, _) = request else {
            return Err("expected native input".into());
        };
        let capacity = (ext.capacity)(width, height, format)?;
        let visible = heif_pixels::PlanarInfo::required_bytes(width, height, format)
            .ok_or("invalid input geometry")?;
        let (mut buffer, setup_ns) = meter::caller_buffer(capacity)?;
        setup = Some((buffer.capacity(), setup_ns, buffer.as_ptr()));
        buffer.truncate(visible);
        let mut source = io::stdin().lock();
        source.read_exact(&mut buffer)?;
        if source.read(&mut [0u8])? != 0 {
            return Err("trailing planar input".into());
        }
        input = buffer;
    } else {
        io::stdin().lock().read_to_end(&mut input)?;
    }
    // Keep both caller-owned input buffers outside timing and heap tracking.
    let color = if let Request::Alpha(format, _) = request {
        let len = heif_pixels::PlanarInfo::required_bytes(width, height, format)
            .ok_or("invalid alpha layout")?;
        if input.len() != len + (width * height) as usize * format.bytes_per_sample() {
            return Err("incorrect alpha input length".into());
        }
        let mask = input.split_off(len);
        let bytes = std::mem::replace(&mut input, mask);
        Some(heif_pixels::PlanarImage {
            width,
            height,
            format,
            source_color: heif_pixels::ENCODE_COLOR,
            bytes,
        })
    } else {
        None
    };
    let mut stats = bench::Timing::default();
    let heap = mode == "heap";
    let timer = (!heap).then_some(&mut stats);
    let (output, elapsed) = meter::measure(heap, || match request {
        Request::Alpha(_, mode) => {
            if threads != 1 {
                return Err(EncodeError::Invalid("alpha benchmark threads"));
            }
            bench::encode_planar_with_alpha(
                color.as_ref().expect("prepared alpha input"),
                &input,
                heif_pixels::AlphaOptions::new(mode),
                timer,
            )
        }
        Request::Rgba(mode) => {
            // The pinned reference applies private x265 thread options to
            // color only. Default alpha dispatch preserves that behavior.
            if threads != 1 {
                return Err(EncodeError::Invalid("RGBA benchmark threads"));
            }
            bench::encode_rgba(
                &input,
                width,
                height,
                heif_pixels::AlphaOptions::new(mode),
                timer,
            )
        }
        Request::Rgb(q) => bench::encode(&input, width, height, q, threads, timer),
        Request::RgbLossless => bench::encode_lossless(&input, width, height, threads, timer),
        Request::Planar(format, mode) => match (&extension, setup) {
            (Some(ext), Some(_)) => {
                (ext.encode)(&mut input, width, height, format, mode, threads, timer)
            }
            _ => bench::encode_planar(&input, width, height, format, mode, threads, timer),
        },
    });
    let bytes = output?;
    let (peak, count) = meter::stats(heap, &bytes)?;
    if let Some((capacity, _, ptr)) = setup {
        if !input.is_empty() || input.capacity() != capacity || input.as_ptr() != ptr {
            return Err("input allocation was not retained".into());
        }
    }
    if emit {
        io::stdout().lock().write_all(&bytes)?;
    } else {
        print!(
            "{width} {height} {} {elapsed} {} {} {peak} {count}",
            bytes.len(),
            stats.ns,
            stats.calls
        );
        if let Some((capacity, setup_ns, _)) = setup {
            print!(" {capacity} {setup_ns}");
        }
        println!();
    }
    Ok(())
}
