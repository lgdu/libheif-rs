// SPDX-License-Identifier: LGPL-3.0-or-later
//! Emit the primary image at its native bit depth, without HDR composition.
use heif_avif::WideFormat;
use heif_core::ImageIndex;
use std::io::{self, Read, Write};

type Error = Box<dyn std::error::Error>;

fn layout(data: &[u8]) -> Result<(u8, bool), Error> {
    let index = ImageIndex::parse(data)?;
    let id = index.primary_id();
    let item = index.item(id).ok_or("missing primary")?;
    let alpha = index.alpha_image_id(id)?.is_some();
    let depth = match &item.kind {
        b"grid" => heif_avif::grid_format(&index.grid()?)?.bit_depth(),
        b"av01" => {
            // pixi may be absent. The decoder validates the full AV1 config
            // and decoded sample format after we select the output API.
            let config = index.primary()?.av1_config.ok_or("missing av1C")?;
            match config.get(2).ok_or("short av1C")? & 0x60 {
                0 => 8,
                0x40 => 10,
                0x60 => 12,
                _ => return Err("invalid AV1 bit depth".into()),
            }
        }
        _ => return Err("unsupported primary item type".into()),
    };
    Ok((depth, alpha))
}

fn run() -> Result<(), Error> {
    const LIMIT: u64 = 256 * 1024 * 1024;
    let mut data = Vec::new();
    io::stdin().lock().take(LIMIT + 1).read_to_end(&mut data)?;
    if data.is_empty() || data.len() as u64 > LIMIT {
        return Err("expected nonempty AVIF up to 256 MiB".into());
    }
    let (depth, alpha) = layout(&data)?;
    let (width, height, pixels) = match (depth, alpha) {
        (8, false) => {
            let image = heif_avif::decode(&data)?;
            (image.width, image.height, image.rgb)
        }
        (8, true) => {
            let image = heif_avif::decode_rgba(&data)?;
            (image.width, image.height, image.rgba)
        }
        (10 | 12, _) => {
            let image = if alpha {
                heif_avif::decode_wide_rgba(&data, WideFormat::RgbaLe)?.0
            } else {
                heif_avif::decode_wide(&data, WideFormat::RgbLe)?
            };
            if image.bit_depth != depth {
                return Err("decoded depth mismatch".into());
            }
            (image.width, image.height, image.bytes)
        }
        _ => return Err("unsupported bit depth".into()),
    };
    let channels = if alpha { 4 } else { 3 };
    let sample_size = if depth == 8 { 1 } else { 2 };
    if pixels.len() != width as usize * height as usize * channels * sample_size {
        return Err("decoded length mismatch".into());
    }
    let mut out = io::stdout().lock();
    writeln!(out, "{width} {height} {depth} {channels}")?;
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
