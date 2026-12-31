// SPDX-License-Identifier: LGPL-3.0-or-later
//! Emit a single packet for all three decoders, with no RGB conversion.
use heif_core::ImageIndex;
use heif_pixels::{
    AlphaOptions, ENCODE_COLOR,
    EncodeMode::{Lossless, Lossy},
    Format::*,
    PlanarImage,
};
use std::fs;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.is_empty() {
        let c = PlanarImage {
            width: 64,
            height: 64,
            format: I420p10,
            source_color: ENCODE_COLOR,
            bytes: fs::read("420h.yuv")?,
        };
        let a = fs::read("g10.yuv")?;
        for (i, (color, alpha)) in [
            (Lossy(48), Lossy(48)),
            (Lossless, Lossy(48)),
            (Lossy(48), Lossless),
            (Lossless, Lossless),
        ]
        .into_iter()
        .enumerate()
        {
            let o = AlphaOptions {
                color,
                alpha,
                threads: Some(1),
                premultiplied: false,
            };
            fs::write(
                format!("independent-{i}.heic"),
                heif_heic::encode_planar_with_alpha(&c, &a, o)?,
            )?;
            fs::write(
                format!("independent-{i}.avif"),
                heif_avif::encode_planar_with_alpha(&c, &a, o)?,
            )?;
        }
        return Ok(());
    }
    let data = if args[0] == "extract" {
        fs::read(&args[1])?
    } else {
        let pic = PlanarImage {
            width: args[0].parse()?,
            height: args[1].parse()?,
            format: match args[2].as_str() {
                "8" => I444,
                "10" => I444p10,
                "12" => I444p12,
                _ => unreachable!(),
            },
            bytes: fs::read("q.yuv")?,
            source_color: ENCODE_COLOR,
        };
        let data = heif_heic::encode_planar(&pic, Lossy(args[3].parse()?))?;
        fs::write("q.heic", &data)?;
        data
    };
    let index = ImageIndex::parse(&data)?;
    let item = index.resolve(index.primary_id())?;
    fs::write("q.config", item.hevc_config.or(item.av1_config).unwrap())?;
    fs::write("q.packet", &item.data)?;
    Ok(())
}
