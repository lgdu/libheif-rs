// SPDX-License-Identifier: LGPL-3.0-or-later
//! Feed one chart into the public Rust API. The caller supplies a local ICC profile.
use heif_heic::{HdrImage, HdrPrimaries, IccIntent, IccTarget, SdrToneMap};
use std::io::{Read, Write};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let profile = std::fs::read(std::env::args_os().nth(1).ok_or("missing ICC profile")?)?;
    let target = IccTarget::from_profile(&profile, IccIntent::Perceptual)?;
    let mut image = HdrImage {
        width: 500,
        height: 300,
        headroom: 1.,
        rgb16_le: vec![0; 500 * 300 * 6],
    };
    std::io::stdin().read_exact(&mut image.rgb16_le)?;
    let values = image.to_icc16(HdrPrimaries::Bt2020, &target, SdrToneMap::Clip, 1.)?;
    let mut output = std::io::BufWriter::new(std::io::stdout().lock());
    for code in values {
        output.write_all(&code.to_le_bytes())?;
    }
    output.flush()?;
    Ok(())
}
