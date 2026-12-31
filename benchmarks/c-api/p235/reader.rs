// SPDX-License-Identifier: LGPL-3.0-or-later
//! A 96-frame clip with sixteen closed prediction groups and no still.
use heif_core::{SequenceMovie, SequencePlays};
use heif_pixels::{ENCODE_COLOR, EncodeMode, Format, PlanarImage};
use std::fs;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn plane(i: u32, alpha: bool) -> PlanarImage {
    let mut bytes = Vec::new();
    for c in if alpha { 3..4 } else { 0..3 } {
        let n = if c == 1 || c == 2 { 32 } else { 64 };
        for k in 0..n * n {
            let mut v = (i * 4 * 4096 + c * 4096 + k + 1).wrapping_mul(0x9e3779b9);
            v ^= v >> 13;
            bytes.push((v.wrapping_mul(0xf1357ae5) >> 24) as u8);
        }
    }
    PlanarImage {
        width: 64,
        height: 64,
        bytes,
        format: if alpha { Format::I400 } else { Format::I420 },
        source_color: ENCODE_COLOR,
    }
}

fn save(key: &str, bytes: Vec<u8>) -> Result<()> {
    let movie = SequenceMovie::parse(&bytes)?;
    let t = movie.media_track(movie.tracks()[0].id)?;
    let mut layout = String::new();
    let mut total = 0;
    let mut groups = [0; 16];
    for lane in [&t, t.alpha_track().unwrap()] {
        assert_eq!(lane.samples().len(), 96);
        for (i, s) in lane.samples().iter().enumerate() {
            assert_eq!(s.is_sync, i % 6 == 0);
            let offset = s.bytes.as_ptr() as usize - bytes.as_ptr() as usize;
            layout.push_str(&format!("{offset} {}\n", s.bytes.len()));
            total += s.bytes.len();
            groups[i / 6] += s.bytes.len();
        }
    }
    fs::write(format!("{key}.layout"), layout)?;
    fs::write(key, bytes)?;
    println!("{key},{total},{}", groups.iter().max().unwrap());
    Ok(())
}

fn main() -> Result<()> {
    let mut heic = heif_heic::SequenceEncoder::with_b_frames(
        heif_heic::SequenceEncodingOptions {
            color: EncodeMode::Lossless,
            keyframe_interval: 6,
            plays: SequencePlays::Finite(2),
            ..Default::default()
        },
        2,
    )?;
    let mut avif = heif_avif::SequenceEncoder::new(heif_avif::SequenceEncodingOptions {
        color: EncodeMode::Lossless,
        keyframe_interval: 6,
        plays: SequencePlays::Finite(2),
        ..Default::default()
    })?;
    for i in 0..96 {
        let (p, a) = (plane(i, false), plane(i, true));
        heic.push_frame(&p, Some(&a), 24 + i % 5)?;
        avif.push_frame(&p, Some(&a), 24 + i % 5)?;
    }
    save("reader.heics", heic.finish()?)?;
    save("reader.avifs", avif.finish()?)
}
