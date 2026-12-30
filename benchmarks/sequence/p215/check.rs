// SPDX-License-Identifier: LGPL-3.0-or-later
//! Exercise both the physical media timeline and the edited display timeline.
#[path = "../p141/stream.rs"]
mod stream;

use heif_core::{
    AudioDescription, AudioSample, AvifTrack, FragmentWindow, HeicTrack, PlayerExportOptions,
    SequenceConfig, SequenceDescriptions, SequenceEdit, SequenceEditList, SequenceMovie,
    SequenceMuxer, SequencePlays, SequenceWriter, VisualHandler,
};
use heif_pixels::{ENCODE_COLOR, EncodeMode, Format, PlanarImage};
use heif_sequence::{SequenceDecoder, SequenceFrame};
use std::fs;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

const DT: [u32; 6] = [40, 20, 60, 40, 20, 60];
const ORDER: [usize; 8] = [1, 2, 5, 4, 3, 1, 2, 5];

fn plane(i: usize, role: usize) -> PlanarImage {
    let (format, size) = if role == 0 {
        (Format::I420, 6144)
    } else {
        (Format::I400, 4096)
    };
    PlanarImage {
        width: 64,
        height: 64,
        format,
        bytes: if i == 0 && role == 1 {
            vec![0; size]
        } else {
            (0..size)
                .map(|n| (16 + (13 * n + n / 64 + 29 * i + 71 * role) % 220) as u8)
                .collect()
        },
        source_color: ENCODE_COLOR,
    }
}

fn encode(codec: &str, interval: u32) -> Result<Vec<u8>> {
    macro_rules! run {
        ($backend:ident) => {{
            let mut enc = $backend::SequenceEncoder::new($backend::SequenceEncodingOptions {
                color: EncodeMode::Lossless,
                alpha: EncodeMode::Lossless,
                timescale: 90000,
                threads: 1,
                keyframe_interval: interval,
                plays: SequencePlays::Finite(1),
            })?;
            for (i, dt) in DT.into_iter().enumerate() {
                enc.push_frame_with_depth(
                    &plane(i, 0),
                    Some(&plane(i, 1)),
                    Some(&plane(i, 2)),
                    90 * dt,
                )?;
            }
            enc.finish()?
        }};
    }
    Ok(if codec == "av1" {
        run!(heif_avif)
    } else {
        run!(heif_heic)
    })
}

fn edited(source: &[u8], codec: &str, gap: u64, audio: bool) -> Result<Vec<u8>> {
    let mut writer = SequenceWriter::new(64, 64, 90000, SequencePlays::Finite(2), ENCODE_COLOR)?;
    let mut edits = vec![SequenceEdit {
        duration: 80,
        media_time: Some(3600),
        rate: 65536,
    }];
    if gap > 0 {
        edits.push(SequenceEdit {
            duration: gap,
            media_time: None,
            rate: 65536,
        });
    }
    edits.push(SequenceEdit::reverse(120, 21600, 65536)?);
    writer.set_edits(SequenceEditList::new(1000, &edits, Some(110 + gap))?);
    let mut mux = SequenceMuxer::new(1000)?;
    macro_rules! build {
        ($track:ident, $config:ident, $field:ident) => {{
            let t = $track::parse(source)?;
            let a = t.alpha_track().unwrap();
            let d = t.depth_track().unwrap();
            for (i, dt) in DT.into_iter().enumerate() {
                writer.push_sample(t.samples()[i].bytes, dt * 90, true)?;
                writer.push_alpha(a.samples()[i].bytes, true)?;
                writer.push_depth(d.samples()[i].bytes, true)?;
            }
            let color = [SequenceConfig::$config(t.$field); 2];
            let alpha = [SequenceConfig::$config(a.$field); 2];
            let depth = [SequenceConfig::$config(d.$field); 2];
            writer.finish_into(
                &mut mux,
                VisualHandler::Picture,
                SequenceDescriptions {
                    configs: &color,
                    indices: &[1, 1, 1, 2, 2, 2],
                },
                Some(SequenceDescriptions {
                    configs: &alpha,
                    indices: &[1, 1, 2, 2, 2, 2],
                }),
                Some(SequenceDescriptions {
                    configs: &depth,
                    indices: &[1, 1, 1, 1, 2, 2],
                }),
            )?;
        }};
    }
    if codec == "av1" {
        build!(AvifTrack, Avif, av1_config);
    } else {
        build!(HeicTrack, Heic, hevc_config);
    }
    if audio {
        let pcm = vec![0; (310 + 2 * gap) as usize * 48 * 2];
        let samples: Vec<_> = pcm
            .chunks(1920)
            .map(|p| AudioSample::new(p, (p.len() / 2) as u32))
            .collect();
        mux.add_audio_track(48000, &[AudioDescription::pcm_s16le(48000, 1)], &samples)?;
    }
    let ids = [901, 73, 2, 11];
    Ok(mux.finish_with_track_ids(&ids[..3 + usize::from(audio)], false)?)
}

fn pixels(frame: &SequenceFrame, index: usize) {
    assert_eq!(frame.image.bytes, plane(index, 0).bytes);
    assert_eq!(frame.alpha.as_ref().unwrap().bytes, plane(index, 1).bytes);
    assert_eq!(frame.depth.as_ref().unwrap().bytes, plane(index, 2).bytes);
}

fn verify(data: &[u8], gap: u64) -> Result<()> {
    let mut seq = SequenceDecoder::with_track(data, 0, 1, 2)?;
    let scale = u64::from(seq.timescale());
    let mut pts = 0;
    let mut times = Vec::new();
    for (i, index) in ORDER.into_iter().enumerate() {
        if i == 2 || i == 7 {
            pts += gap;
        }
        let dt = if i == 7 { 30 } else { u64::from(DT[index]) };
        let frame = seq.next().ok_or("missing visible frame")??;
        pixels(&frame, index);
        assert_eq!(
            (frame.pts * 1000, u64::from(frame.duration) * 1000),
            (pts * scale, dt * scale)
        );
        times.push((frame.pts, frame.duration));
        pts += dt;
    }
    assert!(seq.next().is_none());
    assert_eq!(pts, 310 + 2 * gap);
    for i in [7, 0, 6, 2, 1, 4, 3, 5] {
        if gap != 0 {
            assert!(seq.seek_timestamp(80 * scale / 1000).is_err());
        }
        let (pts, dt) = times[i];
        for f in [
            seq.seek_frame(i as u64)?,
            seq.seek_timestamp(pts)?,
            seq.seek_timestamp(pts + u64::from(dt) - 1)?,
        ] {
            assert_eq!((f.pts, f.duration), (pts, dt));
            pixels(&f, ORDER[i]);
        }
    }
    assert!(seq.seek_frame(8).is_err());
    assert!(seq.seek_timestamp(pts * scale / 1000).is_err());
    Ok(())
}

fn check(codec: &str, source: &[u8], gap: u64, audio: bool) -> Result<()> {
    let original = edited(source, codec, gap, audio)?;
    let movie = SequenceMovie::parse(&original)?;
    assert_eq!(movie.timescale, 1000);
    assert_eq!(movie.duration, 310 + 2 * gap);
    if audio {
        let packets = movie.audio_windows(11)?;
        assert_eq!(
            packets.iter().map(|p| u64::from(p.duration)).sum::<u64>(),
            movie.duration * 48
        );
    }
    if audio && gap == 0 {
        fs::write(format!("{codec}.split"), movie.to_fragmented(160)?)?;
    }
    let frag = movie.to_fragmented(45)?;
    stream::verify(&frag)?;
    let label = format!("{codec}-{gap}-{}", u8::from(audio));
    fs::write(format!("{label}.source"), &original)?;
    fs::write(format!("{label}.fragmented"), &frag)?;
    let mut bytes = None;
    for input in [&original, &frag] {
        verify(input, gap)?;
        let options = PlayerExportOptions {
            handler: VisualHandler::Video,
            allow_edits: gap != 0,
            ..Default::default()
        };
        let out = if codec == "av1" {
            AvifTrack::parse(input)?.export_for_player(options)?
        } else {
            HeicTrack::parse(input)?.export_for_player(options)?
        };
        assert_eq!((out.frames, out.preroll, out.plays), (8, 0, 2));
        verify(&out.bytes, gap)?;
        if gap > 0 {
            // The first source frame is clipped from all normal edits and
            // provides a transparent slate on each independent visual track.
            let fill = PlayerExportOptions {
                allow_edits: false,
                ..options
            };
            let filled = if codec == "av1" {
                AvifTrack::parse(input)?.export_for_player_with_gap_frame(fill, 0)?
            } else {
                HeicTrack::parse(input)?.export_for_player_with_gap_frame(fill, 0)?
            };
            assert_eq!((filled.frames, filled.preroll, filled.edits), (10, 0, 0));
            let timeline = [1, 2, 0, 5, 4, 3, 1, 2, 0, 5];
            let mut decoder = SequenceDecoder::new(&filled.bytes)?;
            let mut at = 0;
            for (j, index) in timeline.into_iter().enumerate() {
                let frame = decoder.next().unwrap()?;
                let dt = match j {
                    2 | 8 => 20,
                    9 => 30,
                    _ => DT[index],
                };
                assert_eq!((frame.pts, frame.duration), (at, 90 * dt));
                at += 90 * u64::from(dt);
                pixels(&frame, index);
            }
            assert!(decoder.next().is_none());
            assert_eq!(at, 350 * 90);
            fs::write(format!("{label}.filled.mp4"), filled.bytes)?;
        }
        let exported = SequenceMovie::parse(&out.bytes)?;
        if audio {
            let at = exported
                .tracks()
                .iter()
                .find(|t| t.handler == *b"soun")
                .unwrap();
            assert_eq!(at.timescale, 48000);
            assert_eq!(
                exported
                    .audio_windows(at.id)?
                    .iter()
                    .map(|p| u64::from(p.duration))
                    .sum::<u64>(),
                movie.duration * 48
            );
        }
        for (tr, new) in movie.tracks()[..3].iter().zip(exported.tracks()) {
            let src = movie.samples(tr.id)?;
            let dst = exported.samples(new.id)?;
            assert_eq!(dst.len(), ORDER.len());
            for (sample, pos) in dst.iter().zip(ORDER) {
                assert_eq!(sample.bytes, src[pos].bytes);
                assert_eq!(sample.description_index, src[pos].description_index);
            }
        }
        if let Some(prior) = bytes.as_ref() {
            assert_eq!(prior, &out.bytes);
        }
        bytes = Some(out.bytes);
    }
    fs::write(format!("{label}.mp4"), bytes.unwrap())?;
    Ok(())
}

fn main() -> Result<()> {
    if let Some(path) = std::env::args().nth(1) {
        if let Some(output) = std::env::args().nth(2) {
            let data = fs::read(path)?;
            let movie = SequenceMovie::parse(&data)?;
            assert_eq!(movie.tracks().len(), 2);
            let cut = u64::from(movie.timescale) * 110 / 1000;
            let data = movie.to_fragmented(cut)?;
            stream::verify(&data)?;
            let fragmented = SequenceMovie::parse(&data)?;
            for t in movie.tracks() {
                let source = movie.samples(t.id)?;
                assert_eq!(source.len(), 4);
                assert_eq!(fragmented.sample_chunk_starts(t.id)?, [0, 3]);
                let samples = fragmented.samples(t.id)?;
                assert_eq!(samples.len(), 4);
                for (a, b) in source.iter().zip(&samples) {
                    assert_eq!(
                        (a.bytes, a.pts, a.dts, a.duration),
                        (b.bytes, b.pts, b.dts, b.duration)
                    );
                }
            }
            fs::write(output, data)?;
            return Ok(());
        }
        return packets(&fs::read(path)?);
    }
    for codec in ["av1", "hevc"] {
        let data = encode(codec, 1)?;
        check_window(codec)?;
        fs::write(format!("{codec}.mp4"), &data)?;
        for gap in [0, 20] {
            for audio in [false, true] {
                eprintln!("{codec} gap={gap} audio={audio}");
                check(codec, &data, gap, audio)?;
            }
        }
    }
    Ok(())
}

fn check_window(codec: &str) -> Result<()> {
    // A time cut is allowed to land inside the first GOP. Open the prefix,
    // then merge the next fragments before discarding any reference packets.
    let source = encode(codec, 4)?;
    let movie = SequenceMovie::parse(&source)?;
    let id = movie.tracks()[0].id;
    let ticks = u64::from(movie.timescale) * 60 / 1000;
    let frag = movie.to_fragmented(ticks)?;
    let joint = movie.to_sync_fragmented(ticks)?;
    fs::write(format!("{codec}.gop.mp4"), &frag)?;
    fs::write(format!("{codec}.sync.mp4"), &joint)?;
    let mut counts = Vec::new();
    for (data, aligned) in [(&frag, false), (&joint, true)] {
        stream::verify(data)?;
        let mut window = FragmentWindow::new(data.len());
        let mut offset = 0;
        let mut total = 0;
        let mut groups = 0;
        while offset < data.len() {
            let edge = data.len().min(offset + 71);
            let n = if groups == 0 || aligned {
                window.push(&data[offset..edge])?
            } else {
                window.extend_group(&data[offset..edge])?
            };
            assert_ne!(n, 0);
            offset += n;
            if window.group_ready() {
                groups += 1;
                if aligned || offset == data.len() || groups == 1 {
                    let (base, decoder) =
                        SequenceDecoder::from_window(&window, id, 1, Default::default())?;
                    assert_eq!(base, DT[..total].iter().map(|&n| u64::from(n) * 90).sum());
                    let mut current = total;
                    for frame in decoder {
                        let f = frame?;
                        pixels(&f, current);
                        assert_eq!(
                            f.pts + base,
                            DT[..current].iter().map(|&n| u64::from(n) * 90).sum()
                        );
                        current += 1;
                    }
                    if aligned || offset == data.len() {
                        total = current;
                        window.discard_group()?;
                    } else {
                        assert_eq!(current, 2);
                    }
                }
            }
        }
        assert_eq!(total, 6);
        window.finish()?;
        counts.push(groups);
    }
    eprintln!("{codec} GOP groups {counts:?}");
    assert!(counts[0] > counts[1]);
    Ok(())
}

fn packets(data: &[u8]) -> Result<()> {
    stream::verify(data)?;
    verify(data, 0)?;
    let m = SequenceMovie::parse(data)?;
    let mut decoder = SequenceDecoder::media_once(data, 901, 1)?;
    let (kind, dist) = m.recovery_distances(11)?.ok_or("missing recovery map")?;
    assert_eq!(kind, *b"roll");
    assert_eq!(dist.len(), 16);
    for (i, d) in dist.into_iter().enumerate() {
        assert_eq!(d, Some(if i < 8 { -1 } else { -2 }));
    }
    assert_eq!(m.audio_preroll(11, 13)?, Some(11..13));
    for (i, t) in m.tracks().iter().enumerate() {
        for (pos, s) in m.sample_iter(t.id)?.enumerate() {
            // Keep the raw iterator live across decoder advances.
            if t.id == 901 {
                let frame = decoder.next().ok_or("media packet")??;
                pixels(&frame, pos);
                assert_eq!((s.dts, s.decode_duration), (frame.pts, frame.duration));
            }
            let offset = s.bytes.as_ptr() as usize - data.as_ptr() as usize;
            println!(
                "{i} {} {} {} {offset} {}",
                s.pts,
                s.dts,
                s.decode_duration,
                s.bytes.len()
            );
        }
    }
    assert!(decoder.next().is_none());
    Ok(())
}
