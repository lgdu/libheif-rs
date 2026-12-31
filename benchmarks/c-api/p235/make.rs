// SPDX-License-Identifier: LGPL-3.0-or-later
//! Deterministic planes, elementary streams and a short two-sample animation.
use heif_core::{ImageIndex, SequencePlays};
use heif_pixels::{ENCODE_COLOR, EncodeMode, Format, PlanarImage, PlanarInfo};
use std::fs;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn image(width: u32, height: u32, format: Format, seed: u16) -> PlanarImage {
    let bytes = PlanarInfo::required_bytes(width, height, format).unwrap();
    let mut pixels = Vec::with_capacity(bytes);
    let scale = 1u32 << format.bit_depth();
    let step = format.bytes_per_sample();
    for i in 0..bytes / step {
        let a = i as u32;
        let sample = ((a % width) * 13 + (a / width) * 37 + u32::from(seed) * 29 + a / 19) % scale;
        pixels.extend_from_slice(&(sample as u16).to_le_bytes()[..step]);
    }
    PlanarImage {
        width,
        height,
        format,
        bytes: pixels,
        source_color: ENCODE_COLOR,
    }
}

fn make() -> Result<()> {
    use Format::*;
    for (name, format, w, h) in [
        ("g8", I400, 64, 64),
        ("g10", I400p10, 64, 64),
        ("g12", I400p12, 64, 64),
        ("420", I420, 64, 64),
        ("420h", I420p10, 64, 64),
        ("422", I422, 64, 64),
        ("444h", I444p10, 64, 64),
        ("g128", I400, 128, 128),
        ("g256", I400, 256, 256),
    ] {
        let raster = image(w, h, format, 1);
        fs::write(format!("{name}.yuv"), &raster.bytes)?;
        for codec in ["heic", "avif"] {
            let data = if codec == "heic" {
                heif_heic::encode_planar(&raster, EncodeMode::Lossless)?
            } else {
                heif_avif::encode_planar(&raster, EncodeMode::Lossless)?
            };
            let prefix = format!("{name}.{codec}");
            let index = ImageIndex::parse(&data)?;
            let item = index.resolve(index.primary_id())?;
            assert_eq!((item.width, item.height), (w, h));
            fs::write(
                format!("{prefix}.config"),
                item.hevc_config.or(item.av1_config).unwrap(),
            )?;
            fs::write(format!("{prefix}.packet"), &item.data)?;
            fs::write(prefix, data)?;
        }
    }
    macro_rules! short {
        ($codec:ident,$extension:literal) => {{
            let mut encoder = $codec::SequenceEncoder::new($codec::SequenceEncodingOptions {
                color: EncodeMode::Lossless,
                alpha: EncodeMode::Lossless,
                timescale: 1000,
                threads: 1,
                keyframe_interval: 1,
                plays: SequencePlays::Finite(1),
            })?;
            for (seed, time) in [(2, 47), (3, 71)] {
                encoder.push_frame(&image(64, 64, I420, seed), None, time)?;
            }
            fs::write(concat!("short.", $extension), encoder.finish()?)?;
        }};
    }
    let model = calibration();
    fs::write("nonlinear.sei", model.to_aux_subtype()?)?;
    short!(heif_heic, "heic");
    short!(heif_avif, "avif");
    Ok(())
}

fn calibration() -> heif_core::DepthRepresentation {
    heif_core::DepthRepresentation {
        kind: heif_core::DepthType::NonuniformDisparity,
        z_near: Some(0.25),
        z_far: Some(64.0),
        d_min: Some(-2.0),
        d_max: Some(30.0),
        disparity_reference_view: Some(7),
        nonlinear_model: vec![1, 3, 7],
    }
}

fn main() -> Result<()> {
    match std::env::args().nth(1).as_deref() {
        None => make(),
        Some("strict") => {
            let data = fs::read("hidden.bin")?;
            assert!(ImageIndex::parse(&data).is_err());
            let dir = ImageIndex::parse_for_libheif(&data)?;
            dir.resolve(dir.primary_id())?;
            assert!(dir.resolve(82).is_err());
            Ok(())
        }
        Some("edit") => {
            let data = fs::read("base.bin")?;
            let w = heif_core::RegionWriter::new(&data)?;
            let file = w.write_with_property(1, *b"pasp", &[0, 0, 0, 4, 0, 0, 0, 3], false)?;
            fs::write("edited.bin", file)?;
            Ok(())
        }
        Some("depth") => {
            let data = fs::read("base.bin")?;
            let dir = ImageIndex::parse(&data)?;
            for id in [2, 3] {
                assert_eq!(dir.depth_image_id(id)?, Some(5));
                assert_eq!(dir.depth_representation(id)?, Some(calibration()));
            }
            Ok(())
        }
        _ => Err("unexpected test".into()),
    }
}
