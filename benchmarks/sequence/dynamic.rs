// SPDX-License-Identifier: LGPL-3.0-or-later
//! Concatenate closed GOPs, preserving the source compressed samples.
use heif_core::{
    CttsVersion, MixedTrack, SequenceConfig, SequenceDescriptions, SequenceEdit, SequenceEditList,
    SequencePlays, SequenceWriter, VisualEntry,
};
use heif_sequence::{SequenceDecoder, SequenceFrame};
use std::{error::Error, io::Write};

fn config<'a>(t: &'a MixedTrack<'_>) -> SequenceConfig<'a> {
    match t.sample_entry(0).unwrap() {
        VisualEntry::Av1(e) => SequenceConfig::Avif(e.av1_config),
        VisualEntry::Avc(e) => SequenceConfig::Avc(e.avc_config),
        VisualEntry::Vvc(e) => SequenceConfig::Vvc(e.vvc_config),
        VisualEntry::Hevc(e) => SequenceConfig::Heic(e.hevc_config),
        VisualEntry::Jpeg(e) => SequenceConfig::Jpeg(e.jpeg_config),
        VisualEntry::Jpeg2000(e) => SequenceConfig::Jpeg2000(e.header),
        VisualEntry::Uncompressed(e) => SequenceConfig::Uncompressed(&e.layout),
    }
    .with_dimensions(t.width as u16, t.height as u16)
}

fn file(a: &[u8], b: &[u8], mode: &str, switch: bool) -> Result<Vec<u8>, Box<dyn Error>> {
    let tracks = [MixedTrack::parse(a)?, MixedTrack::parse(b)?];
    let mut w = SequenceWriter::new(
        tracks[1].width as u16,
        64,
        1000,
        SequencePlays::Finite(if mode == "split" { 2 } else { 1 }),
        heif_pixels::ENCODE_COLOR,
    )?;
    let rev = SequenceEdit::reverse;
    match mode {
        "reverse" => w.set_edits(SequenceEditList::new(1000, &[rev(270, 270, 65536)?], None)?),
        "reverse-ctts" => w.set_edits(SequenceEditList::new(1000, &[rev(180, 270, 98304)?], None)?),
        "split" => w.set_edits(SequenceEditList::new(
            1000,
            &[
                rev(80, 260, 131072)?,
                SequenceEdit {
                    duration: 10,
                    media_time: None,
                    rate: 65536,
                },
                SequenceEdit {
                    duration: 95,
                    media_time: Some(20),
                    rate: 65536,
                },
                rev(130, 150, 32768)?,
            ],
            Some(55),
        )?),
        "ctts0" => w.set_ctts_version(CttsVersion::V0),
        "ctts1" | "normal" => {}
        _ => return Err("unknown playback case".into()),
    }
    let mut ids = Vec::new();
    for i in 0..9 {
        let k = usize::from(switch && (3..6).contains(&i));
        let t = &tracks[k];
        let s = t.samples()[i];
        let mapped =
            mode.contains("ctts") && matches!(t.sample_entry(i), Some(VisualEntry::Av1(_)));
        let display = if mapped {
            i / 3 * 3 + [0, 2, 1][i % 3]
        } else {
            i
        };
        w.push_sample_at(s.bytes, t.samples()[display].duration, s.is_sync, display)?;
        ids.push(k as u32 + 1);
    }
    let configs = tracks.each_ref().map(config);
    Ok(w.finish_with_descriptions(
        SequenceDescriptions {
            configs: &configs[..if switch { 2 } else { 1 }],
            indices: &ids,
        },
        None,
        None,
    )?)
}
pub(super) fn same(a: &SequenceFrame, b: &SequenceFrame) {
    assert_eq!(
        (a.index, a.sample_index, a.play_index, a.pts, a.duration),
        (b.index, b.sample_index, b.play_index, b.pts, b.duration)
    );
    assert_eq!(
        (a.image.width, a.image.height, a.image.format),
        (b.image.width, b.image.height, b.image.format)
    );
    assert!(a.image.bytes == b.image.bytes);
}
pub fn check(args: &[String]) -> Result<(), Box<dyn Error>> {
    let a = std::fs::read(&args[3])?;
    let b = std::fs::read(&args[4])?;
    let bytes = file(&a, &b, &args[5], args[6] != "base")?;
    std::fs::write(&args[2], &bytes)?;
    let mut out = std::io::stdout().lock();
    let mut d = SequenceDecoder::with_track(&bytes, 0, 1, 2)?;
    let scale = d.timescale();
    let t = d.track();
    assert_eq!(t.description_count(), if args[6] == "base" { 1 } else { 2 });
    for (i, s) in t.samples().iter().enumerate() {
        let (w, h) = t.sample_dimensions(i).unwrap();
        writeln!(
            out,
            "s {} {} {} {} {} {} {} {}",
            s.description_index,
            w,
            h,
            s.dts,
            s.decode_duration,
            t.composition_time(i).unwrap(),
            s.pts,
            s.duration
        )?;
    }
    let frames = d.by_ref().collect::<Result<Vec<_>, _>>()?;
    for f in &frames {
        let img = &f.image;
        writeln!(
            out,
            "f {} {} {} {scale} {} {} {} {}",
            f.sample_index,
            f.pts,
            f.duration,
            img.width,
            img.height,
            img.format.bit_depth(),
            img.bytes.len()
        )?;
        out.write_all(&img.bytes)?;
    }
    for threads in [1, 4] {
        d = SequenceDecoder::with_track(&bytes, 0, threads, 2)?;
        for f in &frames {
            same(f, &d.next().unwrap()?);
        }
        assert!(d.next().is_none());
        for (i, f) in frames.iter().enumerate().rev() {
            same(f, &d.seek_frame(i as u64)?);
            same(f, &d.seek_timestamp(f.pts)?);
            same(f, &d.seek_timestamp(f.pts + u64::from(f.duration) - 1)?);
            if let Some(g) = frames.get(i + 1) {
                same(g, &d.next().unwrap()?);
            }
        }
        assert!(d.seek_frame(frames.len() as u64).is_err());
        assert!(d.seek_timestamp(u64::MAX).is_err());
        if args[5] == "split" {
            assert!(d.seek_timestamp(85 * u64::from(scale) / 1000).is_err());
        }
        // Exercise the codec-specific streaming and seeking paths separately.
        macro_rules! native {
            ($decoder:expr) => {{
                let mut stream = $decoder;
                for f in &frames {
                    let g = stream.next().unwrap()?;
                    assert_eq!(
                        (g.index, g.play_index, g.sample_index, g.pts, g.duration),
                        (f.index, f.play_index, f.sample_index, f.pts, f.duration)
                    );
                    assert!(g.image.bytes == f.image.bytes);
                }
                assert!(stream.next().is_none());
                let mut c = stream.into_cursor();
                for (i, f) in frames.iter().enumerate().rev() {
                    assert!(c.seek_frame(i as u64)?.image.bytes == f.image.bytes);
                    assert!(
                        c.seek_timestamp(f.pts + u64::from(f.duration) - 1)?
                            .image
                            .bytes
                            == f.image.bytes
                    );
                }
            }};
        }
        if matches!(args[6].as_str(), "base" | "size") {
            if matches!(d.track().sample_entry(0), Some(VisualEntry::Av1(_))) {
                native!(heif_avif::SequenceDecoder::with_options(
                    &bytes,
                    heif_avif::SequenceOptions {
                        threads,
                        frame_delay: threads,
                        max_plays: 2,
                        ignore_edit_list: false
                    }
                )?);
            } else {
                native!(heif_heic::SequenceDecoder::with_playback(
                    &bytes, threads, 2
                )?);
            }
        }
    }
    Ok(())
}

pub fn public(args: &[String]) -> Result<(), Box<dyn Error>> {
    let file = std::fs::read(&args[3])?;
    let n = args[4].parse::<usize>()?;
    let missing = args[5] == "missing-alpha";
    let mut player = SequenceDecoder::new(&file)?;
    let mut seek = SequenceDecoder::with_track(&file, 0, 4, 1)?;
    let mut jumps = 0;
    let eq = |a: &heif_pixels::PlanarImage, b: &heif_pixels::PlanarImage| {
        assert_eq!(
            (a.width, a.height, a.format, a.source_color),
            (b.width, b.height, b.format, b.source_color)
        );
        assert!(a.bytes == b.bytes);
    };
    macro_rules! compare {
        ($native:expr) => {{
            let mut d = $native;
            assert_eq!(player.timescale(), d.timescale());
            for i in 0..n {
                let f = d.next().unwrap()?;
                let g = player.next().unwrap()?;
                assert_eq!(
                    (f.index, f.pts, f.duration, f.sample_index, f.premultiplied),
                    (g.index, g.pts, g.duration, g.sample_index, g.premultiplied)
                );
                let validate = |v: &SequenceFrame| {
                    eq(&f.image, &v.image);
                    for (a, b) in [(&f.alpha, &v.alpha), (&f.depth, &v.depth)] {
                        assert_eq!(a.is_some(), b.is_some());
                        if let (Some(x), Some(y)) = (a, b) {
                            eq(x, y);
                        }
                    }
                };
                validate(&g);
                if [0, n / 2, n - 1].contains(&i) {
                    for target in [
                        seek.seek_frame(i as u64)?,
                        seek.seek_timestamp(g.pts + u64::from(g.duration) - 1)?,
                    ] {
                        same(&target, &g);
                        validate(&target);
                        jumps += 1;
                    }
                }
            }
            if missing {
                assert!(d.next().unwrap().is_err() && player.next().unwrap().is_err());
            }
            assert!(d.next().is_none() && player.next().is_none());
        }};
    }
    if args[2] == "avif" {
        compare!(heif_avif::SequenceDecoder::new(&file)?);
    } else {
        compare!(heif_heic::SequenceDecoder::new(&file)?);
    }
    println!("{n} {jumps}");
    Ok(())
}
