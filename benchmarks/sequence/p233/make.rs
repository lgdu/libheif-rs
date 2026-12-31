// SPDX-License-Identifier: LGPL-3.0-or-later
mod fields;
mod levels;
mod palette;
use heif_core::SingleImage;
use heif_jpeg::{CmykPolarity, ColorModel, InkBlackPoint, InkIntent, InkProfile};
use std::fs::{read, write};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn ink(name: &str, coverage: bool) -> Result<()> {
    let bytes = read(format!("{name}.jpg"))?;
    let (header, model) = heif_jpeg::inspect_color(&bytes)?;
    let (width, height) = (header.width, header.height);
    let split = header.scan;
    let file = SingleImage::Jpeg {
        prefix: &bytes[..split],
        packet: &bytes[split..],
    }
    .mux_jpeg(width, height, false, heif_pixels::ENCODE_COLOR)?;
    write(format!("{name}.heif"), &file)?;
    let polarity = if coverage {
        assert_eq!(model, ColorModel::Cmyk { adobe: false });
        assert!(matches!(
            heif_jpeg::decode_cmyk(&file, CmykPolarity::default()),
            Err(heif_jpeg::Error::Unsupported("unspecified CMYK polarity"))
        ));
        CmykPolarity::Coverage
    } else {
        CmykPolarity::RequireAdobe
    };
    let raster = heif_jpeg::decode_cmyk(&file, polarity)?;
    let direct = heif_jpeg::decode_cmyk_packet(&[], &bytes, (width, height), polarity)?;
    assert!(raster.inks == direct.inks && raster.icc_profile == direct.icc_profile);
    if coverage {
        let opposite = heif_jpeg::decode_cmyk_packet(
            &bytes[..split],
            &bytes[split..],
            (width, height),
            CmykPolarity::Inverted,
        )?;
        assert!(
            raster
                .inks
                .iter()
                .zip(&opposite.inks)
                .all(|(a, b)| *a == !*b)
        );
        if raster.icc_profile.is_none() {
            write("inks.raw", &raster.inks)?;
            return Ok(());
        }
    }
    let profile = raster.icc_profile.as_deref().ok_or("missing ICC")?;
    write("input.icc", profile)?;
    write("inks.raw", &raster.inks)?;
    println!(
        "{}",
        if model == ColorModel::Ycck {
            "YCCK"
        } else {
            "CMYK"
        }
    );
    let stride = (width as usize * height as usize).div_ceil(65536);
    let sampled: Vec<u8> = raster
        .inks
        .chunks_exact(4)
        .step_by(stride)
        .flatten()
        .copied()
        .collect();
    for (i, intent) in [
        InkIntent::Perceptual,
        InkIntent::RelativeColorimetric,
        InkIntent::Saturation,
        InkIntent::AbsoluteColorimetric,
    ]
    .into_iter()
    .enumerate()
    {
        let transform = match InkProfile::parse(profile, intent) {
            Err(e) => {
                println!("{i} reject {e}");
                continue;
            }
            Ok(t) => t,
        };
        let rendered = transform.to_srgb(&sampled)?;
        if stride == 1 {
            assert!(raster.to_srgb(intent)? == rendered);
        }
        for (mode, policy) in [
            ("neutral", InkBlackPoint::Neutral),
            ("raw", InkBlackPoint::None),
        ] {
            let reference = InkProfile::parse_with_black_point(profile, intent, policy)?;
            write(format!("{mode}-{i}.rgb"), reference.to_srgb(&sampled)?)?;
        }
        write(format!("out-{i}.rgb"), rendered)?;
        let (mut lo, mut hi) = (0, 0);
        for p in sampled.chunks_exact(4) {
            for x in transform.linear_srgb(p.try_into().unwrap()) {
                lo += usize::from(x < 0.);
                hi += usize::from(x > 1.);
            }
        }
        println!("{i} ok {lo} {hi}");
    }
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().collect();
    match args[1].as_str() {
        "fields" => fields::run(&args[2]),
        "palette" => palette::run(),
        "levels" => levels::run(),
        "ink" => ink(&args[2], false),
        "coverage" => ink(&args[2], true),
        _ => Err("unknown probe".into()),
    }
}
