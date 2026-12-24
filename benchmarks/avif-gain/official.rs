// SPDX-License-Identifier: LGPL-3.0-or-later
//! Emit the primary image without HDR composition. On alpha inputs
//! --libheif selects the compatibility policy and reports the coded mask depth.
//! --wide-rgba requests RGBA10 from a picture with 8-bit colour and alpha.
mod av1;
mod seek;

use heif_avif::{AlphaPrecision, WideFormat};
use heif_core::ImageIndex;
use std::io::{self, Read, Write};

type Error = Box<dyn std::error::Error>;

fn layout(data: &[u8]) -> Result<(u8, Option<u8>), Error> {
    let index = ImageIndex::parse(data)?;
    let id = index.primary_id();
    let item = index.item(id).ok_or("missing primary")?;
    let alpha_id = index.alpha_image_id(id)?;
    let (depth, alpha) = match &item.kind {
        b"grid" => {
            let grid = index.grid()?;
            (heif_avif::grid_format(&grid)?.bit_depth(), grid.has_alpha)
        }
        b"av01" => (av1::depth(index.primary()?.av1_config)?, alpha_id.is_some()),
        _ => return Err("unsupported primary item type".into()),
    };
    if !alpha {
        return Ok((depth, None));
    }
    // Direct AV1 alpha can inherit its dimensions from the primary when
    // older writers omitted ispe. Use the same resolver as the decoder.
    if let Some(child) = alpha_id.filter(|&i| index.item(i).is_some_and(|v| &v.kind == b"av01")) {
        return Ok((depth, Some(av1::depth(index.resolve(child)?.av1_config)?)));
    }
    // Read av1C, not the packed output depth. The decoder checks uniformity
    // across all tiles, including shared colour/alpha sources.
    let grid = index.avif_alpha_grid()?.ok_or("missing alpha grid")?;
    let tile = grid.tiles.first().ok_or("missing alpha tile")?;
    Ok((depth, Some(av1::depth(tile.av1_config)?)))
}

// Compare selected AV1 layers and named items to an independent YUV reader.
// Keep these explicit requests separate from the default primary replay.
fn planar(data: &[u8], args: &[String]) -> Result<(), Error> {
    let image = match args {
        [mode, threads] if mode == "primary" => {
            heif_avif::decode_planar_with_threads(data, threads.parse()?)?
        }
        [mode, id] if mode == "item" => heif_avif::decode_item_planar(data, id.parse()?)?,
        [mode, id, point, threads] if mode == "point" => {
            heif_avif::decode_item_planar_at_operating_point(
                data,
                id.parse()?,
                point.parse()?,
                threads.parse()?,
            )?
        }
        _ => return Err("expected primary THREADS, item ID or point ID OP THREADS".into()),
    };
    let mut out = io::stdout().lock();
    writeln!(
        out,
        "{} {} {} {}",
        image.width,
        image.height,
        image.format.bit_depth(),
        image.format.chroma_id()
    )?;
    out.write_all(&image.bytes)?;
    out.flush()?;
    Ok(())
}

fn sequence(data: &[u8], mode: &str, passes: u32) -> Result<(), Error> {
    let mut out = io::stdout().lock();
    let packets = mode == "packets";
    let trace = matches!(mode, "edited" | "delayed" | "media");
    let options = heif_avif::SequenceOptions {
        threads: match mode {
            "packets" | "edited" => 1,
            "delayed" | "media" => 4,
            _ => mode.parse()?,
        },
        frame_delay: if matches!(mode, "delayed" | "media") {
            4
        } else {
            1
        },
        ignore_edit_list: mode == "media",
        max_plays: passes,
    };
    let mut decoder = heif_avif::SequenceDecoder::with_options(data, options)?;
    let track = decoder.track();
    writeln!(
        out,
        "{} {} {} {} {} {}",
        track.id,
        track.width,
        track.height,
        track.movie_timescale,
        track.movie_duration,
        track.timescale
    )?;
    if packets {
        writeln!(
            out,
            "{} {} {}",
            track.samples().len(),
            track.duration,
            track.av1_config.len()
        )?;
        out.write_all(track.av1_config)?;
        for sample in track.samples() {
            writeln!(
                out,
                "{} {} {} {}",
                sample.pts,
                sample.duration,
                u8::from(sample.is_sync),
                sample.bytes.len()
            )?;
            out.write_all(sample.bytes)?;
        }
    } else {
        let plays = match track.plays {
            heif_core::SequencePlays::Infinite => 0,
            heif_core::SequencePlays::Finite(n) => n,
        };
        writeln!(
            out,
            "{} {} {} {} {}",
            plays,
            track.alpha_track().map_or(0, |t| t.id),
            track.depth_track().map_or(0, |t| t.id),
            track.audio_track_ids().len(),
            track.track_duration
        )?;
        let count = decoder.frame_count();
        if trace {
            writeln!(out, "{} {}", count, decoder.duration())?;
        }
        let loops = if options.ignore_edit_list {
            1
        } else if plays == 0 {
            passes
        } else {
            u64::from(passes).min(plays) as u32
        };
        for pass in 0..loops {
            for i in 0..count {
                let mut frame = match decoder.next().ok_or("premature end")? {
                    Ok(frame) => frame,
                    Err(e) => {
                        if decoder.next().is_some() {
                            return Err("decoder continued after error".into());
                        }
                        return Err(e.into());
                    }
                };
                if (frame.play_index, frame.index) != (pass, i) {
                    return Err("frame order".into());
                }
                if trace {
                    writeln!(out, "{} {}", frame.sample_index, decoder.pending_samples())?;
                }
                let image = &frame.image;
                writeln!(
                    out,
                    "{} {} {} {} {} {} {} {} {}",
                    frame.pts,
                    frame.duration,
                    image.width,
                    image.height,
                    image.format.bit_depth(),
                    image.format.chroma_id(),
                    frame.alpha.as_ref().map_or(0, |p| p.format.bit_depth()),
                    frame.depth.as_ref().map_or(0, |p| p.format.bit_depth()),
                    u8::from(
                        frame
                            .alpha
                            .as_ref()
                            .is_some_and(|p| p.source_color.full_range)
                    )
                )?;
                out.write_all(&image.bytes)?;
                for plane in [&frame.alpha, &frame.depth].into_iter().flatten() {
                    if plane.format.plane_count() != 1
                        || plane.width != image.width
                        || plane.height != image.height
                    {
                        return Err("unexpected auxiliary format".into());
                    }
                    out.write_all(&plane.bytes)?;
                }
                if frame
                    .alpha
                    .as_ref()
                    .is_some_and(|a| !a.source_color.full_range)
                {
                    frame.expand_alpha_to_full_range()?;
                    out.write_all(&frame.alpha.as_ref().unwrap().bytes)?;
                }
            }
        }
        if decoder.next().is_some() || decoder.next().is_some() {
            return Err("unexpected frame after end".into());
        }
    }
    out.flush()?;
    Ok(())
}

fn run() -> Result<(), Error> {
    const LIMIT: u64 = 256 * 1024 * 1024;
    let mut data = Vec::new();
    io::stdin().lock().take(LIMIT + 1).read_to_end(&mut data)?;
    if data.is_empty() || data.len() as u64 > LIMIT {
        return Err("expected nonempty AVIF up to 256 MiB".into());
    }
    let (mut compat, mut wide) = (false, false);
    let mut args = std::env::args().skip(1).peekable();
    if args.peek().is_some_and(|arg| arg == "--seek") {
        args.next();
        let threads = args.next().ok_or("missing thread count")?.parse()?;
        let passes = args.next().ok_or("missing pass count")?.parse()?;
        let delay = args.next().map(|n| n.parse()).transpose()?.unwrap_or(1);
        if args.next().is_some() {
            return Err("invalid seek arguments".into());
        }
        return seek::run(&data, threads, passes, delay);
    }
    if args.peek().is_some_and(|arg| arg == "--sequence") {
        args.next();
        let mode = args.next().ok_or("missing sequence mode")?;
        let passes = args.next().map(|arg| arg.parse()).transpose()?.unwrap_or(1);
        if !(1..=4).contains(&passes) || args.next().is_some() {
            return Err("invalid sequence arguments".into());
        }
        return sequence(&data, &mode, passes);
    }
    if args.peek().is_some_and(|arg| arg == "--yuv") {
        return planar(&data, &args.skip(1).collect::<Vec<_>>());
    }
    for arg in args {
        match arg.as_str() {
            "--libheif" if !compat => compat = true,
            "--wide-rgba" if !wide => wide = true,
            _ => return Err("expected [--libheif] [--wide-rgba]".into()),
        }
    }
    let (depth, alpha) = layout(&data)?;
    if wide && (depth, alpha) != (8, Some(8)) {
        return Err("expected 8-bit RGBA input".into());
    }
    let depth = if wide { 10 } else { depth };
    let (width, height, output_depth, pixels) = match (depth, alpha.is_some()) {
        (8, false) => {
            let image = heif_avif::decode(&data)?;
            (image.width, image.height, depth, image.rgb)
        }
        (8, true) => {
            let image = if compat {
                heif_avif::decode_rgba_with_precision(&data, AlphaPrecision::Libheif)?
            } else {
                heif_avif::decode_rgba(&data)?
            };
            (image.width, image.height, depth, image.rgba)
        }
        (10 | 12, _) => {
            let image = if alpha.is_none() {
                heif_avif::decode_wide(&data, WideFormat::RgbLe)?
            } else if compat {
                heif_avif::decode_wide_rgba_with_precision(
                    &data,
                    WideFormat::RgbaLe,
                    AlphaPrecision::Libheif,
                )?
                .0
            } else {
                heif_avif::decode_wide_rgba(&data, WideFormat::RgbaLe)?.0
            };
            let expected = if compat {
                depth
            } else {
                depth.max(alpha.unwrap_or(0))
            };
            if image.bit_depth != expected {
                return Err("decoded depth mismatch".into());
            }
            (image.width, image.height, image.bit_depth, image.bytes)
        }
        _ => return Err("unsupported bit depth".into()),
    };
    let channels = if alpha.is_some() { 4 } else { 3 };
    let sample_size = if output_depth == 8 { 1 } else { 2 };
    if pixels.len() != width as usize * height as usize * channels * sample_size {
        return Err("decoded length mismatch".into());
    }
    let mut out = io::stdout().lock();
    write!(out, "{width} {height} {output_depth} {channels}")?;
    if compat {
        write!(out, " {}", alpha.ok_or("expected alpha")?)?;
    }
    writeln!(out)?;
    out.write_all(&pixels)?;
    out.flush()?;
    Ok(())
}

fn main() {
    if let Err(error) = run() {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
