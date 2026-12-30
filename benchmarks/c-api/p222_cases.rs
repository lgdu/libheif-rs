// SPDX-License-Identifier: LGPL-3.0-or-later
//! Generate a real reordered track, or remove one parent from an imported still.
use heif_core::{HeicTrack, ImageIndex, RegionWriter, SequencePlays};
use heif_heic::{SequenceEncoder, SequenceEncodingOptions};
use heif_pixels::{ENCODE_COLOR, EncodeMode, Format, PlanarImage};
use std::fs;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn reordered(path: &str) -> Result<()> {
    let mut encoder = SequenceEncoder::with_b_frames(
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
    let times = [37, 20, 55, 16, 62, 30, 40];
    for (i, dt) in times.into_iter().enumerate() {
        let mut bytes = vec![128; 6144];
        bytes[..4096].fill(32 + i as u8 * 21);
        encoder.push_frame(
            &PlanarImage {
                width: 64,
                height: 64,
                format: Format::I420,
                source_color: ENCODE_COLOR,
                bytes,
            },
            None,
            dt,
        )?;
    }
    let file = encoder.finish()?;
    let track = HeicTrack::parse(&file)?;
    let mut switched = false;
    for (i, dt) in times.into_iter().enumerate() {
        let timing = track.frame_timing(i).unwrap();
        assert_eq!(timing.duration, dt);
        switched |= i != timing.sample_index;
        print!("{}", timing.sample_index);
    }
    println!();
    assert!(switched);
    fs::write(path, file)?;
    Ok(())
}

fn remove(path: &str, owner: u32, out: &str) -> Result<()> {
    let data = fs::read(path)?;
    let old = ImageIndex::parse(&data)?;
    println!(
        "{},{}",
        old.raw_item_data(1, 1 << 24)?.len(),
        old.raw_item_data(2, 1 << 24)?.len()
    );
    let mut file = data.clone();
    for (id, kind) in [(3, *b"thmb"), (4, *b"auxl"), (5, *b"auxl")] {
        file = RegionWriter::new(&file)?.write_without_image_reference(kind, id, owner)?;
    }
    let index = ImageIndex::parse(&file)?;
    assert_eq!(old.primary_id(), index.primary_id());
    assert_eq!(old.items(), index.items());
    for id in 1..=5 {
        assert_eq!(
            old.raw_item_data(id, 1 << 24)?,
            index.raw_item_data(id, 1 << 24)?
        );
    }
    fs::write(out, file)?;
    Ok(())
}

fn main() -> Result<()> {
    let args = std::env::args().collect::<Vec<_>>();
    match args.len() {
        2 => reordered(&args[1]),
        4 => remove(&args[1], args[2].parse()?, &args[3]),
        _ => Err("expected output or input owner output".into()),
    }
}
