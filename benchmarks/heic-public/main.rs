// SPDX-License-Identifier: LGPL-3.0-or-later
//! Decode the primary image or read the animation. Exit 1 for a rejected image, 2 for worker failure.
mod seek;
mod sequence;
use heif_core::{ImageIndex, Orientation, OverlayImage, PrimaryItem, grid_crop};
use heif_heic::{AlphaPrecision::Libheif, WideFormat};
use std::{
    env,
    error::Error,
    fs,
    io::{self, Write},
    process::ExitCode,
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn depth(item: &PrimaryItem<'_>) -> i32 {
    item.pixel_depths
        .and_then(|p| p.first().copied())
        // hvcC bitDepthLumaMinus8 when the optional pixi is absent.
        .or_else(|| item.hevc_config?.get(17).map(|v| (v & 7) + 8))
        .map_or(-1, i32::from)
}

// The overlay canvas inherits the first placement's native depth,
// including when that input is clipped out or is itself a canvas.
fn overlay_depth(image: &OverlayImage<'_>) -> Result<i32> {
    let id = image.layers.first().ok_or("empty overlay")?.id;
    if let Some(child) = image.nested(id) {
        return overlay_depth(child);
    }
    let first = match image.derived(id) {
        Some(graph) => graph.nodes().first(),
        None => image.node(id),
    };
    Ok(depth(&first.ok_or("missing overlay input")?.item))
}

fn info(data: &[u8]) -> Result<Vec<u8>> {
    let index = ImageIndex::parse(data)?;
    let id = index.primary_id();
    let kind = index.item(id).ok_or("missing primary item")?.kind;
    let count = index.top_level_images().count();
    let grid = u8::from(&kind == b"grid");
    let ((w, h), bits, alpha) = match &kind {
        b"hvc1" | b"av01" => {
            // A depth/metadata auxiliary must not be mistaken for an Alpha graph.
            let image = index.primary()?;
            let (ops, crop) = index.coded_transforms(id)?;
            let rotate = |(w, h), op: &Orientation| {
                if matches!(op, Orientation::Rotate(1 | 3)) {
                    (h, w)
                } else {
                    (w, h)
                }
            };
            let (before, after) = ops.split_at_checked(crop).ok_or("invalid crop order")?;
            let mut size = before.iter().fold((image.width, image.height), rotate);
            if let Some(clap) = image.clean_aperture {
                let (_, _, w, h) = grid_crop(size.0, size.1, clap)?;
                size = (w, h);
            }
            (
                after.iter().fold(size, rotate),
                depth(&image),
                index.alpha_image_id(id)?.is_some(),
            )
        }
        b"grid" if !index.is_nested_derived(id) => {
            let image = index.grid()?;
            (
                image.display_dimensions()?,
                depth(image.tiles.first().ok_or("empty grid")?),
                image.has_alpha,
            )
        }
        b"iovl" => {
            let image = index.overlay_image(id)?;
            (image.display_size, overlay_depth(&image)?, false)
        }
        _ => {
            let (base, mask, _) = index.derived_primary_graphs()?;
            let first = base.nodes().first().ok_or("empty image")?;
            (base.root().display_size, depth(&first.item), mask.is_some())
        }
    };
    Ok(format!("{w} {h} {bits} {} {count} {grid}\n", u8::from(alpha)).into_bytes())
}

// Report actual output geometry independently of parsed container metadata.
fn decode(data: &[u8], threads: u32, mode: &str) -> Result<(u32, u32, u8, Vec<u8>)> {
    Ok(match mode {
        "rgb8" => {
            let image = heif_heic::decode_with_threads(data, threads)?;
            (image.width, image.height, 8, image.rgb)
        }
        "rgba8" => {
            let image = heif_heic::decode_rgba_with_threads_and_precision(data, threads, Libheif)?;
            (image.width, image.height, 8, image.rgba)
        }
        "wide" | "wide-alpha" => {
            let image = if mode == "wide" {
                heif_heic::decode_wide_with_threads(data, WideFormat::RgbLe, threads)?
            } else {
                heif_heic::decode_wide_rgba_with_threads_and_precision(
                    data,
                    WideFormat::RgbaLe,
                    threads,
                    Libheif,
                )?
                .0
            };
            (image.width, image.height, image.bit_depth, image.bytes)
        }
        _ => unreachable!(),
    })
}

fn run() -> Result<ExitCode> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let [file, threads, mode] = args.as_slice() else {
        return Err("expected file, thread count and mode".into());
    };
    let threads = match threads.to_str() {
        Some("1") => 1,
        Some("2") => 2,
        Some("4") => 4,
        _ => return Err("expected 1, 2 or 4 threads".into()),
    };
    let Some(
        mode @ ("info" | "time-rgb8" | "rgb8" | "rgba8" | "wide" | "wide-alpha" | "packets"
        | "sequence" | "seek" | "reorder"),
    ) = mode.to_str()
    else {
        return Err("unknown output mode".into());
    };
    if !fs::metadata(file)?.is_file() {
        return Err("expected a regular file".into());
    }
    let data = fs::read(file)?;
    if mode == "time-rgb8" {
        let start = std::time::Instant::now();
        let image = heif_heic::decode_with_threads(&data, threads)?;
        let ns = start.elapsed().as_nanos();
        println!("{} {} {} {ns}", image.width, image.height, image.rgb.len());
        return Ok(ExitCode::SUCCESS);
    }
    if matches!(mode, "packets" | "sequence" | "seek" | "reorder") {
        if matches!(mode, "seek" | "reorder") {
            let mut out = io::stdout().lock();
            seek::run(&data, threads, &mut out, mode == "reorder")?;
            out.flush()?;
        } else {
            sequence::run(&data, threads, mode)?;
        }
        return Ok(ExitCode::SUCCESS);
    }
    let response = if mode == "info" {
        info(&data).map(|bytes| (None, bytes))
    } else {
        decode(&data, threads, mode).map(|(w, h, d, bytes)| (Some((w, h, d)), bytes))
    };
    let (geometry, pixels) = match response {
        Ok(response) => response,
        Err(e) => {
            eprintln!("{e}");
            return Ok(ExitCode::FAILURE);
        }
    };
    let mut out = io::stdout().lock();
    if let Some((w, h, d)) = geometry {
        writeln!(out, "{w} {h} {d}")?;
    }
    out.write_all(&pixels)?;
    out.flush()?;
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    run().unwrap_or_else(|e| {
        eprintln!("{e}");
        ExitCode::from(2)
    })
}
