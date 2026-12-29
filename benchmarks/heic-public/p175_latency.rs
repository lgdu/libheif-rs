// SPDX-License-Identifier: LGPL-3.0-or-later
//! Same executable source for both versions. One CPU and one decoder worker.
use heif_core::{
    ImageIndex, SequenceConfig, SequenceDescriptions, SequenceMovie, SequencePlays, SequenceWriter,
};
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
        for (count, multi) in [(24, false), (21312, false), (106560, false), (106560, true)] {
            if multi && !args.iter().any(|v| v == "--p18") {
                continue;
            }
            let mut writer =
                SequenceWriter::with_optional_color(64, 64, 24000, SequencePlays::Finite(1), None)?;
            for _ in 0..count {
                writer.push_sample(&item.data, 1000, true)?;
            }
            if multi {
                // Two stsd entries with the same decoder configuration isolate
                // changes in description indexing from bitstream differences.
                let indices: Vec<_> = (0..count).map(|i| 1 + i / 48 % 2).collect();
                let desc = SequenceDescriptions {
                    configs: &[config, config],
                    indices: &indices,
                };
                let movie = writer.finish_with_descriptions(desc, None, None)?;
                let m = SequenceMovie::parse(&movie)?;
                let t = m.visual_track(m.tracks()[0].id)?;
                assert!(t.samples().iter().map(|s| s.description_index).eq(indices));
                fs::write("multi.heics", movie)?;
            } else {
                fs::write(format!("{count}.heics"), writer.finish(config, None)?)?;
            }
        }
        return Ok(());
    }
    let mut digest = 0u64;
    let begin = Instant::now();
    let count;
    match args[1].as_str() {
        "first" | "multi-first" => {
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
        "multi-raw" => {
            let m = SequenceMovie::parse(&data)?;
            let t = m.visual_track(m.tracks()[0].id)?;
            count = t.samples().len();
            for s in t.samples() {
                digest = digest
                    .wrapping_mul(257)
                    .wrapping_add(s.description_index as u64);
                for &byte in s.bytes {
                    digest = digest.wrapping_mul(257).wrapping_add(byte as u64);
                }
            }
            black_box(&t);
        }
        "seek" | "multi-seek" | "split" => {
            let m = SequenceMovie::parse(&data)?;
            let t = m.visual_track(m.tracks()[0].id)?;
            count = t.samples().len();
            let lookup = Instant::now();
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
            if args[1] == "split" {
                let queries = lookup.elapsed().as_nanos();
                let index = lookup.duration_since(begin).as_nanos();
                println!("{count} {digest:016x} {index} {queries}");
                return Ok(());
            }
        }
        _ => return Err("unexpected command".into()),
    }
    println!("{count} {digest:016x} {}", begin.elapsed().as_nanos());
    Ok(())
}
