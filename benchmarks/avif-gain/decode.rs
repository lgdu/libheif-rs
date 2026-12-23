// SPDX-License-Identifier: LGPL-3.0-or-later
//! Cross-read AVIF grids and compose their ISO gains for a one-stop BT.2020 display.
mod av1;

use heif_avif::{HdrPrimaries, IsoHdrOptions};
use heif_core::ImageIndex;
use std::{
    env, fs,
    io::{self, Write},
    time::Instant,
};

type Error = Box<dyn std::error::Error>;

fn metadata(input: &[u8]) -> Result<(), Error> {
    let index = ImageIndex::parse(input)?;
    let item = index.iso_gain_map()?.ok_or("missing tmap")?;
    let m = item.metadata;
    let grid = index.iso_primary_grid()?;
    let depth = heif_avif::grid_format(&grid)?.bit_depth();
    let transfer = heif_avif::base_transfer(&grid);
    if !matches!(m.channels, 1 | 3) || !matches!(depth, 8 | 10) {
        return Err("unsupported gain metadata or base depth".into());
    }
    // The reference only consults alternate primaries for non-base-space gains.
    let alternate = if m.use_base_colour_space {
        2
    } else {
        item.alternate_color.ok_or("missing tmap nclx")?.primaries
    };
    print!(
        "{} {} {} {} {}",
        index.primary_id(),
        item.tmap_id,
        item.id,
        m.base_hdr_headroom,
        m.alternate_hdr_headroom,
    );
    for c in 0..usize::from(m.channels) {
        print!(
            " {} {} {} {} {}",
            m.gain_map_min[c],
            m.gain_map_max[c],
            m.gamma[c],
            m.base_offset[c],
            m.alternate_offset[c]
        );
    }
    println!(
        " {} {alternate} {transfer} {depth}",
        u8::from(m.use_base_colour_space)
    );
    Ok(())
}

fn write_rgb(mut rgba: Vec<u8>, step: usize) -> io::Result<()> {
    let pixels = rgba.len() / (4 * step);
    for i in 0..pixels {
        let start = i * 4 * step;
        rgba.copy_within(start..start + 3 * step, i * 3 * step);
    }
    io::stdout().lock().write_all(&rgba[..pixels * 3 * step])
}

fn main() -> Result<(), Error> {
    let args: Vec<_> = env::args().collect();
    if args.len() != 3 {
        return Err("expected 1|2|4 meta|rgb|map|display-hdr|display-rgba|display-time".into());
    }
    let threads = args[1].parse()?;
    if !matches!(threads, 1 | 2 | 4) {
        return Err("invalid thread count".into());
    }
    let input = fs::read("/dev/stdin")?;
    let start = Instant::now();
    match args[2].as_str() {
        "libavif-rgba" => {
            let image = heif_avif::decode_iso_hdr_rgba_libavif(&input, threads, 1.)?;
            io::stdout().lock().write_all(&image.rgba16_le)?;
        }
        "meta" => metadata(&input)?,
        "rgb" => {
            let grid = ImageIndex::parse(&input)?.iso_primary_grid()?;
            let depth = heif_avif::grid_format(&grid)?.bit_depth();
            if grid.has_alpha {
                if depth == 10 {
                    let image = heif_avif::decode_wide_rgba_with_threads(
                        &input,
                        heif_avif::WideFormat::RgbaLe,
                        threads,
                    )?
                    .0;
                    write_rgb(image.bytes, 2)?;
                } else {
                    write_rgb(
                        heif_avif::decode_rgba_with_threads(&input, threads)?.rgba,
                        1,
                    )?;
                }
            } else if depth == 10 {
                let image = heif_avif::decode_wide_with_threads(
                    &input,
                    heif_avif::WideFormat::RgbLe,
                    threads,
                )?;
                io::stdout().lock().write_all(&image.bytes)?;
            } else {
                let image = heif_avif::decode_with_threads(&input, threads)?;
                io::stdout().lock().write_all(&image.rgb)?;
            }
        }
        "map" => {
            let item = ImageIndex::parse(&input)?
                .iso_gain_map()?
                .ok_or("missing tmap")?;
            let depth = match &item.image {
                heif_core::PrimaryImage::Grid(g) => heif_avif::grid_format(g)?.bit_depth(),
                heif_core::PrimaryImage::Coded(i) => av1::depth(i.av1_config)?,
            };
            match item.metadata.channels {
                1 => {
                    let g = heif_avif::decode_iso_gain_map_with_threads(&input, threads)?;
                    eprintln!(
                        "{} {} {}",
                        g.width,
                        g.height,
                        g.headroom.ok_or("missing headroom")?
                    );
                    io::stdout().lock().write_all(&g.samples)?;
                }
                3 if depth == 10 => {
                    let g = heif_avif::decode_iso_gain_map_rgb10_with_threads(&input, threads)?;
                    eprintln!("{} {} {}", g.width, g.height, g.headroom);
                    io::stdout().lock().write_all(&g.rgb10_le)?;
                }
                3 => {
                    let g = heif_avif::decode_iso_gain_map_rgb_with_threads(&input, threads)?;
                    eprintln!("{} {} {}", g.width, g.height, g.headroom);
                    io::stdout().lock().write_all(&g.rgb)?;
                }
                _ => return Err("unsupported gain channel count".into()),
            }
        }
        "display-hdr" | "display-time" | "display-rgba" | "display-rgba-time"
        | "display-rgba-prem" => {
            let options = IsoHdrOptions {
                threads,
                display_headroom_stops: Some(1.),
                output_primaries: Some(HdrPrimaries::Bt2020),
            };
            if args[2].starts_with("display-rgba")
                || (args[2] == "display-hdr"
                    && ImageIndex::parse(&input)?.iso_primary_grid()?.has_alpha)
            {
                let image = heif_avif::decode_iso_hdr_rgba_with_options(&input, options)?;
                let ns = start.elapsed().as_nanos();
                if args[2] == "display-rgba-time" {
                    println!(
                        "{} {} {} {ns}",
                        image.width,
                        image.height,
                        image.rgba16_le.len()
                    );
                } else if args[2] == "display-rgba-prem" {
                    let bytes = image
                        .into_premultiplied_rgba16_le()
                        .map_err(|_| "invalid RGBA16")?;
                    io::stdout().lock().write_all(&bytes)?;
                } else if args[2] == "display-rgba" {
                    io::stdout().lock().write_all(&image.rgba16_le)?;
                } else {
                    write_rgb(image.rgba16_le, 2)?;
                }
                return Ok(());
            }
            let image = heif_avif::decode_iso_hdr_with_options(&input, options)?;
            let ns = start.elapsed().as_nanos();
            if args[2] == "display-hdr" {
                io::stdout().lock().write_all(&image.rgb16_le)?;
            } else {
                println!(
                    "{} {} {} {ns}",
                    image.width,
                    image.height,
                    image.rgb16_le.len()
                );
            }
        }
        _ => return Err("invalid operation".into()),
    }
    Ok(())
}
