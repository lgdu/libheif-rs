// SPDX-License-Identifier: LGPL-3.0-or-later
//! Apply RGB words without passing through an 8-bit image buffer.
use heif_core::ImageIndex;
use std::{env, fs};
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = env::args().collect::<Vec<_>>();
    let data = fs::read(&args[3])?;
    let raw = fs::read("colors.rgb")?;
    assert!(!raw.is_empty() && raw.len() % 6 == 0);
    let samples = raw
        .chunks_exact(6)
        .map(|p| [0, 2, 4].map(|i| u16::from_le_bytes([p[i], p[i + 1]])));
    macro_rules! process {
        ($lib:ident) => {{
            use $lib::{
                HdrImage, HdrPrimaries, IccDeviceLink as Link, IccIntent as I, IccSource as Source,
                IccTarget as Target, SdrToneMap,
            };
            let intent = [
                I::Perceptual,
                I::RelativeColorimetric,
                I::Saturation,
                I::AbsoluteColorimetric,
            ][args[4].parse::<usize>()?];
            match args[2].as_str() {
                "gray" => {
                    let p = $lib::IccGray::from_profile(&data, intent)?;
                    assert!(
                        Source::from_profile(&data, intent).is_err()
                            && Target::from_profile(&data, intent).is_err()
                            && Link::from_profile(&data).is_err()
                    );
                    let xyz = samples
                        .clone()
                        .flat_map(|x| p.linear_bt2020(x[0]))
                        .flat_map(f64::to_le_bytes)
                        .collect::<Vec<_>>();
                    fs::write("colors.f64", xyz)?;
                    let y = samples.map(|x| p.encode_bt2020(x.map(|v| f64::from(v) / 65535.)));
                    fs::write(
                        "colors.out",
                        y.flat_map(u16::to_le_bytes).collect::<Vec<_>>(),
                    )?;
                }
                "gray-policy" => println!(
                    "{}",
                    u8::from($lib::IccGray::from_profile(&data, intent).is_ok())
                ),
                "source" => {
                    let p = Source::from_profile(&data, intent)?;
                    assert!(Link::from_profile(&data).is_err());
                    let bytes = samples
                        .flat_map(|x| p.linear_bt2020(x))
                        .flat_map(f64::to_le_bytes)
                        .collect::<Vec<_>>();
                    fs::write("colors.f64", bytes)?;
                }
                "target" => {
                    let p = Target::from_profile(&data, intent)?;
                    let image = HdrImage {
                        width: (raw.len() / 6) as u32,
                        height: 1,
                        rgb16_le: raw,
                        headroom: 1.,
                    };
                    let words = image.to_icc16(HdrPrimaries::Bt2020, &p, SdrToneMap::Clip, 1.)?;
                    fs::write(
                        "colors.out",
                        words
                            .into_iter()
                            .flat_map(u16::to_le_bytes)
                            .collect::<Vec<_>>(),
                    )?;
                }
                "link" => {
                    let p = Link::from_profile(&data)?;
                    assert!(
                        Source::from_profile(&data, intent).is_err()
                            && Target::from_profile(&data, intent).is_err()
                    );
                    let words = samples.flat_map(|x| p.transform_rgb16(x));
                    fs::write(
                        "colors.out",
                        words.flat_map(u16::to_le_bytes).collect::<Vec<_>>(),
                    )?;
                }
                "embedded" => {
                    let index = ImageIndex::parse(&data)?;
                    let grid = index.iso_primary_grid()?;
                    assert!(grid.icc_profile.is_some());
                    let one = $lib::decode_icc_bt2020_with_intent(&data, 1, intent)?;
                    let four = $lib::decode_icc_bt2020_with_intent(&data, 4, intent)?;
                    assert!(one.rgb16_le == four.rgb16_le);
                    fs::write("colors.out", one.rgb16_le)?;
                }
                "policy" => println!(
                    "{},{},{}",
                    u8::from(Source::from_profile(&data, intent).is_ok()),
                    u8::from(Target::from_profile(&data, intent).is_ok()),
                    u8::from(Link::from_profile(&data).is_ok())
                ),
                _ => unreachable!(),
            }
        }};
    }
    if args[1] == "avif" {
        process!(heif_avif)
    } else {
        process!(heif_heic)
    }
    Ok(())
}
