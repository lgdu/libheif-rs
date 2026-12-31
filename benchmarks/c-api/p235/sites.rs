// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_core::{ChromaLocation, ImageIndex};
use heif_pixels::{ENCODE_COLOR, EncodeMode, Format, PlanarImage};
use std::fs;
fn main() -> Result<(), Box<dyn std::error::Error>> {
    for codec in ["heic", "avif"] {
        for origin in ["upstream", "rust"] {
            for n in [0, 2] {
                let data = fs::read(format!("{origin}-0-{n}.{codec}"))?;
                let d = ImageIndex::parse(&data)?;
                assert_eq!(d.resolve(d.primary_id())?.chroma_location()?, None);
            }
        }
        for bits in [8, 10, 12] {
            let format = match bits {
                8 => Format::I420,
                10 => Format::I420p10,
                12 => Format::I420p12,
                _ => unreachable!(),
            };
            let bytes = fs::read(format!("pulse-{bits}.raw"))?;
            let img = PlanarImage {
                width: 64,
                height: 64,
                format,
                source_color: ENCODE_COLOR,
                bytes,
            };
            for i in 0..=5 {
                let site = ChromaLocation::from_h273(i).unwrap();
                let file = if codec == "avif" {
                    let result = heif_avif::encode_planar_with_chroma_location(
                        &img,
                        EncodeMode::Lossless,
                        1,
                        site,
                    );
                    if !matches!(i, 0 | 2) {
                        assert!(result.is_err());
                        continue;
                    }
                    result?
                } else {
                    heif_heic::encode_planar_with_chroma_location(
                        &img,
                        EncodeMode::Lossless,
                        1,
                        site,
                    )?
                };
                let name = format!("site-{i}-{bits}.{codec}");
                fs::write(&name, &file)?;
                let index = ImageIndex::parse(&file)?;
                let raster = index.resolve(index.primary_id())?;
                assert_eq!(raster.chroma_location()?, Some(site), "{name}");
                if let Some(c) = raster.hevc_config {
                    let entry = heif_core::HevcEntry::parse(c)?;
                    let sps = &entry
                        .config_nals()
                        .iter()
                        .find(|n| n[0] >> 1 == 33)
                        .unwrap()[2..];
                    for len in 0..sps.len() {
                        if let Ok(v) = heif_core::HevcSps::chroma_location(&sps[..len], c[17] & 7) {
                            assert_eq!(v, Some(site));
                        }
                    }
                }
                let native = if codec == "avif" {
                    heif_avif::decode_planar(&file)?
                } else {
                    heif_heic::decode_planar(&file)?
                };
                assert!(native.bytes == img.bytes && native.format == format);
                let up = native.upsample_420(site)?;
                fs::write(format!("{name}.444"), up.bytes)?;
                println!("{name},{i}");
            }
        }
    }
    Ok(())
}
