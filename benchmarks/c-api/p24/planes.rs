// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_core::{HevcEntry, HevcSps, PrimaryItem};
use heif_heic::{DecodeError, decode_planar, encode_planar};
use heif_pixels::{ENCODE_COLOR, EncodeMode, Format, PlanarImage};
use std::{error::Error, fs};
type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn flat(depth: u8, format: Format) -> Result<()> {
    let color = (0..4096)
        .flat_map(|_| {
            ((1_u16 << (depth - 1)) + 1)
                .to_le_bytes()
                .into_iter()
                .take(format.bytes_per_sample())
        })
        .collect();
    let picture = PlanarImage {
        width: 64,
        height: 64,
        format,
        bytes: color,
        source_color: ENCODE_COLOR,
    };
    let file = encode_planar(&picture, EncodeMode::Lossless)?;
    let item = PrimaryItem::parse(&file)?;
    fs::write(format!("flat{depth}.yuv"), picture.bytes)?;
    fs::write(
        format!("flat{depth}.heic.config"),
        item.hevc_config.unwrap(),
    )?;
    fs::write(format!("flat{depth}.heic.packet"), item.data)?;
    Ok(())
}

fn main() -> Result<()> {
    if std::env::args().nth(1).as_deref() == Some("prepare") {
        for (depth, format) in [
            (8, Format::I400),
            (10, Format::I400p10),
            (12, Format::I400p12),
        ] {
            flat(depth, format)?;
        }
        return Ok(());
    }
    for depth in [8, 10, 12] {
        for crop in 0..=1 {
            let visible = if crop == 1 { (61, 59) } else { (64, 64) };
            for width in [1, 2, 4] {
                let data = fs::read(format!("separate-{depth}-{crop}-{width}.heic"))?;
                let item = PrimaryItem::parse(&data)?;
                let config = item.hevc_config.unwrap();
                let entry = HevcEntry::parse(config)?;
                assert_eq!(entry.nal_length_size, width);
                assert_eq!(entry.decoder_configuration()?.as_ref(), config);
                assert_eq!(HevcEntry::picture_count(&item.data, width)?, 3);
                assert!(
                    HevcEntry::picture_count(&item.data[..item.data.len() - 1], width).is_err()
                );
                let sps = &entry
                    .config_nals()
                    .iter()
                    .find(|n| n[0] >> 1 == 33)
                    .unwrap()[2..];
                let parsed = HevcSps::parse(sps, 3, depth - 8)?;
                assert!(parsed.separate_colour_plane);
                assert_eq!(parsed.coded, (64, 64));
                assert_eq!(parsed.visible, visible);
                assert_eq!(parsed.visible, (item.width, item.height));
                assert_eq!(parsed.profile, config[1..13]);
                HevcSps::video_signal(sps, 3, depth - 8)?;
                assert!(HevcSps::parse(&sps[..12], 3, depth - 8).is_err());
                assert!(HevcSps::parse(sps, 1, depth - 8).is_err());
                assert!(HevcSps::parse(sps, 3, 1).is_err());
                assert_eq!(
                    decode_planar(&data).unwrap_err(),
                    DecodeError::Unsupported("separate HEVC color planes")
                );
            }
        }
    }
    let ordinary = fs::read("444h.heic.config")?;
    let entry = HevcEntry::parse(&ordinary)?;
    let sps = entry
        .config_nals()
        .iter()
        .find(|n| n[0] >> 1 == 33)
        .unwrap();
    assert!(!HevcSps::parse(&sps[2..], 3, 2)?.separate_colour_plane);
    Ok(())
}
