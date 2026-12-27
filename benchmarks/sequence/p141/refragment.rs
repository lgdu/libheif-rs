// SPDX-License-Identifier: LGPL-3.0-or-later
//! Recut FFmpeg tracks with AAC and emit the physical decoder preroll.
use heif_core::SequenceMovie;
use std::{env, fs};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let file = fs::read(env::args().nth(1).ok_or("expected source file")?)?;
    let source = SequenceMovie::parse(&file)?;
    let provisional = source.to_fragmented(125)?;
    let recut = SequenceMovie::parse(&provisional)?.to_fragmented(400)?;
    let after = SequenceMovie::parse(&recut)?;
    assert_eq!(source.duration, after.duration);
    for t in source.tracks() {
        let src = source.sample_iter(t.id)?;
        let dst = after.sample_iter(t.id)?;
        assert_eq!(src.len(), dst.len());
        for (a, b) in src.zip(dst) {
            assert_eq!(a.bytes, b.bytes);
            assert_eq!((a.pts, a.dts, a.duration), (b.pts, b.dts, b.duration));
            assert_eq!(a.decode_duration, b.decode_duration);
            assert_eq!(a.description_index, b.description_index);
            assert_eq!(a.is_sync, b.is_sync);
        }
        if &t.handler == b"soun" {
            assert_eq!(source.audio_windows(t.id)?, after.audio_windows(t.id)?);
            assert_eq!(source.recovery_groups(t.id)?, after.recovery_groups(t.id)?);
            for start in after.sample_chunk_starts(t.id)?.into_iter().skip(1) {
                if let Some(range) = after.audio_preroll(t.id, start)? {
                    println!("{} {}", range.start, start);
                }
            }
        }
    }
    fs::write("recut.mp4", recut)?;
    Ok(())
}
