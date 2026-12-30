// SPDX-License-Identifier: LGPL-3.0-or-later
//! Input is interleaved full-range little-endian RGB16, without stride.
use heif_heic::{HdrImage, HdrPrimaries, IccIntent, IccSource, IccTarget, SdrToneMap};
use std::io::{Read, Write};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = std::env::args().collect::<Vec<_>>();
    let profile = std::fs::read(&args[1])?;
    let intent = match args[2].as_str() {
        "0" => IccIntent::Perceptual,
        "1" => IccIntent::RelativeColorimetric,
        "2" => IccIntent::Saturation,
        "3" => IccIntent::AbsoluteColorimetric,
        _ => return Err("intent".into()),
    };
    let mut raw = Vec::new();
    std::io::stdin().read_to_end(&mut raw)?;
    assert!(!raw.is_empty() && raw.len() % 6 == 0);
    let mut out = std::io::BufWriter::new(std::io::stdout().lock());
    if args[3] == "source" {
        let source = IccSource::from_profile(&profile, intent)?;
        for rgb in raw.chunks_exact(6) {
            let code = [0, 2, 4].map(|i| u16::from_le_bytes([rgb[i], rgb[i + 1]]));
            for value in source.linear_bt2020(code) {
                out.write_all(&value.to_le_bytes())?;
            }
        }
    } else {
        let target = IccTarget::from_profile(&profile, intent)?;
        let (headroom, mapping, target_peak) = match args[3].as_str() {
            "display" => (1., SdrToneMap::Clip, 1.),
            "hdr-clip" => (8., SdrToneMap::Clip, 2.),
            "hdr-shoulder" => (8., SdrToneMap::Reinhard, 2.),
            _ => return Err("operation".into()),
        };
        let image = HdrImage {
            width: (raw.len() / 6).try_into()?,
            height: 1,
            headroom,
            rgb16_le: raw,
        };
        for value in image.to_icc16(HdrPrimaries::Bt2020, &target, mapping, target_peak)? {
            out.write_all(&value.to_le_bytes())?;
        }
    }
    out.flush()?;
    Ok(())
}
