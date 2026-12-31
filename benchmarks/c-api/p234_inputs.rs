// SPDX-License-Identifier: LGPL-3.0-or-later
//! Distinguish color and mask by the original compressed sample, never call order.
use heif_core::{HeicTrack, ImageIndex, SequencePlays};
use heif_heic::{SequenceEncoder, SequenceEncodingOptions, encode_planar};
use heif_pixels::{ENCODE_COLOR, EncodeMode, Format, PlanarImage};
use std::{env, fs, path::Path};

fn plane(value: u8) -> PlanarImage {
    PlanarImage {
        width: 64,
        height: 64,
        format: Format::I400,
        source_color: ENCODE_COLOR,
        bytes: vec![value; 4096],
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let arg = env::args().nth(1).unwrap();
    let root = Path::new(&arg);
    let still = encode_planar(&plane(33), EncodeMode::Lossless)?;
    let index = ImageIndex::parse(&still)?;
    println!(
        "{}",
        index.raw_item_data(index.primary_id(), 1 << 20)?.len()
    );
    fs::write(root.join("still.heic"), &still)?;

    let mut enc = SequenceEncoder::with_b_frames(
        SequenceEncodingOptions {
            color: EncodeMode::Lossless,
            alpha: EncodeMode::Lossless,
            timescale: 1000,
            threads: 1,
            keyframe_interval: 12,
            plays: SequencePlays::Finite(1),
        },
        2,
    )?;
    for (i, dt) in [37, 20, 55, 16, 62, 30, 40].into_iter().enumerate() {
        enc.push_frame(
            &plane(32 + i as u8 * 21),
            Some(&plane(192 - i as u8 * 13)),
            dt,
        )?;
    }
    let bytes = enc.finish()?;
    let track = HeicTrack::parse(&bytes)?;
    let mut layout = String::new();
    for (name, t) in [("color", &track), ("mask", track.alpha_track().unwrap())] {
        assert_eq!(t.frame_count(), 7);
        let mut order = String::new();
        for i in 0..7 {
            let k = t.frame_timing(i).unwrap().sample_index;
            order.push_str(&k.to_string());
        }
        assert_ne!(order, "0123456");
        println!("{order}");
        fs::write(root.join(name), t.samples()[0].bytes)?;
        for s in t.samples() {
            let off = s.bytes.as_ptr() as usize - bytes.as_ptr() as usize;
            layout.push_str(&format!("{off} {} {}\n", s.bytes.len(), s.decode_duration));
        }
    }
    fs::write(root.join("layout"), layout)?;
    fs::write(root.join("movie.heics"), bytes)?;
    Ok(())
}
