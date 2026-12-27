// SPDX-License-Identifier: LGPL-3.0-or-later
//! Dump the Rust physical index for comparison with ffprobe on the same file.
use heif_core::{Boxes, SequenceMovie};
use std::{env, fs};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let bytes = fs::read(env::args_os().nth(1).ok_or("missing path")?)?;
    let movie = SequenceMovie::parse(&bytes)?;
    assert!(movie.is_fragmented());
    let [video, audio] = movie.tracks() else {
        return Err("expected video and AAC".into());
    };
    assert_eq!(video.handler, *b"vide");
    assert_eq!(audio.handler, *b"soun");
    assert_eq!(movie.audio_descriptions(audio.id)?[0].kind, *b"mp4a");
    let visual = movie.visual_track(video.id)?;
    assert_eq!(visual.frame_count(), movie.sample_iter(video.id)?.len());
    assert_eq!(
        movie.audio_windows(audio.id)?.len(),
        movie.sample_iter(audio.id)?.len()
    );
    let moofs = Boxes::new(&bytes)
        .map(Result::unwrap)
        .filter(|b| &b.kind == b"moof")
        .count();
    println!("{} {} {}", moofs, video.timescale, audio.timescale);
    for (i, track) in movie.tracks().iter().enumerate() {
        for sample in movie.sample_iter(track.id)? {
            let pos = sample.bytes.as_ptr() as usize - bytes.as_ptr() as usize;
            println!(
                "{i} {} {} {pos} {} {}",
                sample.pts,
                sample.dts,
                sample.bytes.len(),
                u8::from(sample.is_sync),
            );
        }
    }
    Ok(())
}
