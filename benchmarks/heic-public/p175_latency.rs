// SPDX-License-Identifier: LGPL-3.0-or-later
//! Same executable source for both versions. One CPU and one decoder worker.
use heif_core::{ImageIndex, SequenceConfig, SequenceMovie, SequencePlays, SequenceWriter};
use heif_heic::SequenceDecoder;
use std::{env, fs, hint::black_box, time::Instant};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn main() -> Result<()> {
    let args: Vec<_> = env::args().collect();
    let data = fs::read(&args[2])?;
    if args[1] == "create" {
        let index = ImageIndex::parse(&data)?;
        let item = index.primary()?;
        assert_eq!((item.width, item.height), (64, 64));
        let config = SequenceConfig::Heic(item.hevc_config.ok_or("missing hvcC")?);
        for count in [24, 21312, 106560] {
            let mut writer =
                SequenceWriter::with_optional_color(64, 64, 24000, SequencePlays::Finite(1), None)?;
            for _ in 0..count {
                writer.push_sample(&item.data, 1000, true)?;
            }
            fs::write(format!("{count}.heics"), writer.finish(config, None)?)?;
        }
        return Ok(());
    }
    let mut digest = 0u64;
    let begin = Instant::now();
    let count;
    match args[1].as_str() {
        "first" => {
            let mut dec = SequenceDecoder::new(&data)?;
            count = dec.frame_count();
            let frame = dec.next().ok_or("no first frame")??;
            assert_eq!((frame.index, frame.pts, frame.duration), (0, 0, 1000));
            assert_eq!(frame.image.bytes.len(), 6144);
            let elapsed = begin.elapsed();
            for byte in &frame.image.bytes {
                digest = digest.wrapping_mul(257).wrapping_add(*byte as u64);
            }
            println!("{count} {digest:016x} {}", elapsed.as_nanos());
            return Ok(());
        }
        "seek" => {
            let m = SequenceMovie::parse(&data)?;
            let t = m.visual_track(m.tracks()[0].id)?;
            count = t.samples().len();
            let mut state = 1u64;
            for _ in 0..4096 {
                state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
                let tick = state % t.duration;
                let i = t.sample_at_pts(tick).ok_or("invalid time")?;
                let sync = t.nearest_sync_sample(i).ok_or("no sync")?;
                assert_eq!(i as u64, tick / 1000);
                assert_eq!(i, sync);
                digest = digest.wrapping_mul(257).wrapping_add(sync as u64);
            }
            black_box(&t);
        }
        _ => return Err("unexpected command".into()),
    }
    println!("{count} {digest:016x} {}", begin.elapsed().as_nanos());
    Ok(())
}
