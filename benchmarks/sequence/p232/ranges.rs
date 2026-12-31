// SPDX-License-Identifier: LGPL-3.0-or-later
//! Build independent color, opacity and depth clocks with one joint restart every 12 samples.
use heif_core::{
    AvifTrack, FragmentWindow, HeicTrack, SequenceConfig, SequenceDescriptions, SequenceMovie,
    SequencePlays, SequenceWriter, VisualHandler,
};
use heif_pixels::{ENCODE_COLOR, EncodeMode, Format, PlanarImage};
use heif_sequence::SequenceDecoder;
use std::{fs, io::Cursor};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn plane(i: usize, role: usize) -> PlanarImage {
    let mut bytes = vec![(18 + i * 7 + role * 20) as u8; 4096];
    if role == 0 {
        bytes.resize(6144, 128);
    }
    PlanarImage {
        width: 64,
        height: 64,
        format: if role == 0 {
            Format::I420
        } else {
            Format::I400
        },
        bytes,
        source_color: ENCODE_COLOR,
    }
}

fn file(av1: bool) -> Result<Vec<u8>> {
    let mut writer = SequenceWriter::new(64, 64, 1000, SequencePlays::Finite(1), ENCODE_COLOR)?;
    macro_rules! combine {
        ($codec:ident,$track:ident,$kind:ident,$field:ident) => {{
            let mut data = Vec::new();
            for gap in [4, 3, 6] {
                let mut enc = $codec::SequenceEncoder::new($codec::SequenceEncodingOptions {
                    color: EncodeMode::Lossless,
                    alpha: EncodeMode::Lossless,
                    timescale: 1000,
                    threads: 1,
                    keyframe_interval: gap,
                    plays: SequencePlays::Finite(1),
                })?;
                for i in 0..24 {
                    enc.push_frame_with_depth(
                        &plane(i, 0),
                        Some(&plane(i, 1)),
                        Some(&plane(i, 2)),
                        [31, 40, 54, 35][i % 4],
                    )?;
                }
                data.push(enc.finish()?);
            }
            let tracks = data
                .iter()
                .map(|v| $track::parse(v))
                .collect::<std::result::Result<Vec<_>, _>>()?;
            let (c, a, d) = (
                &tracks[0],
                tracks[1].alpha_track().unwrap(),
                tracks[2].depth_track().unwrap(),
            );
            for i in 0..24 {
                let [p, q, r] = [c, a, d].map(|t| t.samples()[i]);
                assert_eq!(
                    [p.is_sync, q.is_sync, r.is_sync],
                    [i % 4 == 0, i % 3 == 0, i % 6 == 0]
                );
                writer.push_sample(p.bytes, p.duration, p.is_sync)?;
                writer.push_alpha(q.bytes, q.is_sync)?;
                writer.push_depth(r.bytes, r.is_sync)?;
            }
            writer.finish_with_handler(
                VisualHandler::Video,
                SequenceDescriptions::single(&SequenceConfig::$kind(c.$field)),
                Some(SequenceDescriptions::single(&SequenceConfig::$kind(
                    a.$field,
                ))),
                Some(SequenceDescriptions::single(&SequenceConfig::$kind(
                    d.$field,
                ))),
            )?
        }};
    }
    Ok(if av1 {
        combine!(heif_avif, AvifTrack, Avif, av1_config)
    } else {
        combine!(heif_heic, HeicTrack, Heic, hevc_config)
    })
}

fn feed(w: &mut FragmentWindow, mut input: &[u8]) -> std::result::Result<(), heif_core::ItemError> {
    while !input.is_empty() {
        let chunk = &input[..input.len().min(67)];
        let n = if w.status()? == heif_core::FragmentStatus::Ready {
            w.extend_group(chunk)?
        } else {
            w.push(chunk)?
        };
        assert_ne!(n, 0);
        input = &input[n..];
    }
    Ok(())
}

fn paused(data: &[u8], end: usize) -> Result<(usize, usize)> {
    let open = |n| FragmentWindow::with_storage_budget(data.len(), n, Default::default());
    let mut w = open(usize::MAX);
    feed(&mut w, &data[..end])?;
    let cap = w.storage_bytes();
    assert!(cap > end);
    let mut small = open(cap - 1);
    assert_eq!(
        feed(&mut small, &data[..end]),
        Err(heif_core::ItemError::Limit)
    );
    assert!(small.storage_bytes() < cap);
    assert!(small.next_packet().is_none());
    let mut w = open(cap);
    feed(&mut w, &data[..end - 1])?;
    assert!(!w.group_ready());
    assert!(w.visual_group(0).is_err());
    assert!(w.packet_checkpoint().is_err());
    assert_eq!(w.finish(), Err(heif_core::ItemError::Truncated));
    feed(&mut w, &data[end - 1..end])?;
    assert_eq!(w.storage_bytes(), cap);
    let point = w.visual_checkpoint(0)?;
    for _ in 0..64 {
        assert_eq!(w.push(&data[end..])?, 0);
        assert_eq!(w.storage_bytes(), cap);
        assert_eq!(w.position(), end as u64);
    }
    // Suspend delivery immediately after the first co-timed image.
    let (_, mut player) = SequenceDecoder::from_window(&w, 0, 1, Default::default())?;
    for i in 0..12 {
        let frame = player.next().unwrap()?;
        assert!(
            frame.image.bytes == plane(i, 0).bytes
                && frame.alpha.unwrap().bytes == plane(i, 1).bytes
                && frame.depth.unwrap().bytes == plane(i, 2).bytes
        );
        assert_eq!(w.storage_bytes(), cap);
    }
    assert!(player.next().is_none());
    drop(player);
    w.discard_group()?;
    let released = w.storage_bytes();
    assert!(released < end);
    w.restore_visual(&point, &mut Cursor::new(data))?;
    assert_eq!(w.storage_bytes(), cap);
    Ok((cap, released))
}

fn main() -> Result<()> {
    use std::io::Write;
    let mut budget = fs::File::create("paused.csv")?;
    writeln!(
        budget,
        "codec,cut,window,queue,budget,released,paused_pushes,frames,planes,short_read_retry,cap_minus_one"
    )?;
    println!(
        "codec,cut,fragments,groups,packets,entries,verified_lanes,short_read_retries,source_bytes,max_buffered"
    );
    for av1 in [false, true] {
        let codec = if av1 { "av1" } else { "hevc" };
        let source = file(av1)?;
        fs::write(format!("{codec}-unequal-flat.mp4"), &source)?;
        let movie = SequenceMovie::parse(&source)?;
        for (cut, data, gop) in [
            ("time", movie.to_fragmented(1)?, 12),
            ("sync", movie.to_joint_sync_fragmented(1)?, 1),
        ] {
            fs::write(format!("{codec}-unequal-{cut}.mp4"), &data)?;
            let mut w = FragmentWindow::new(data.len());
            let mut pos = 0;
            let mut max = 0;
            let mut saved = Vec::new();
            for group in 0..2 {
                for part in 0..gop {
                    loop {
                        let chunk = &data[pos..data.len().min(pos + 53)];
                        let n = if part == 0 {
                            w.push(chunk)?
                        } else {
                            w.extend_group(chunk)?
                        };
                        assert!(n != 0);
                        pos += n;
                        if w.group_ready() {
                            break;
                        }
                    }
                }
                if group == 0 {
                    let (cap, released) = paused(&data, pos)?;
                    writeln!(
                        budget,
                        "{codec},{cut},{pos},{},{cap},{released},64,12,36,1,1",
                        cap - pos
                    )?;
                }
                let point = w.visual_checkpoint(0)?;
                assert_eq!(
                    point.presentation_range(),
                    Some(480 * group..480 * (group + 1))
                );
                max = max.max(w.buffered_bytes());
                saved.push(point);
                w.discard_group()?;
            }
            assert_eq!(pos, data.len());
            assert!(max < data.len());
            w.finish()?;
            let mut entries = 0;
            for point in saved.iter().rev() {
                let interval = point.source_range().unwrap();
                let end = interval.end as usize;
                assert!(
                    w.restore_visual(point, &mut Cursor::new(&data[..end - 1]))
                        .is_err()
                );
                assert!(!w.group_ready());
                let mut reader = Cursor::new(&data);
                w.restore_visual(point, &mut reader)?;
                assert_eq!(reader.position(), interval.end);
                let times = point.presentation_range().unwrap();
                let mut at = times.start;
                for i in (at as usize / 40)..(times.end as usize / 40) {
                    let dt = [31, 40, 54, 35][i % 4];
                    for pts in [at, at + dt / 2, at + dt - 1] {
                        let (base, mut decoder) =
                            SequenceDecoder::from_window_at(&w, 0, pts, 1, Default::default())?;
                        let f = decoder.next().unwrap()?;
                        assert_eq!((base + f.pts as i64, i64::from(f.duration)), (at, dt));
                        assert!(f.image.bytes == plane(i, 0).bytes);
                        assert!(f.alpha.unwrap().bytes == plane(i, 1).bytes);
                        assert!(f.depth.unwrap().bytes == plane(i, 2).bytes);
                        entries += 1;
                    }
                    at += dt;
                }
            }
            println!(
                "{codec},{cut},{},2,72,{entries},{},2,{},{}",
                2 * gop,
                entries * 3,
                data.len(),
                max
            );
        }
    }
    Ok(())
}
