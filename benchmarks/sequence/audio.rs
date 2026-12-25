// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_core::{SequenceEdit, SequenceMovie, SequenceMuxer, SequencePlays, VisualHandler};
use heif_pixels::EncodeMode;
use std::io::Write;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub fn write(args: &[String]) -> Result<()> {
    let case = args[4].as_str();
    let source = std::fs::read(&args[5])?;
    let audio = SequenceMovie::parse(&source)?;
    let id = audio
        .tracks()
        .iter()
        .find(|t| &t.handler == b"soun")
        .ok_or("no audio")?
        .id;
    let mut mux = SequenceMuxer::new(if case == "rounded" { 441000 } else { 48000 })?;
    macro_rules! encode {
        ($codec:ident) => {{
            let mut enc = $codec::SequenceEncoder::new($codec::SequenceEncodingOptions {
                color: EncodeMode::Lossless,
                alpha: EncodeMode::Lossless,
                timescale: if case == "fraction" { 30000 } else { 1000 },
                threads: 1,
                keyframe_interval: 1,
                plays: SequencePlays::Finite(1),
            })?;
            for (i, dt) in [20, 28, 12, 17, 23, 20, 20, 27].into_iter().enumerate() {
                let (color, a, _) = super::joint::planes(i, false);
                let duration = if case == "fraction" { 1001 } else { dt };
                enc.push_frame(&color, Some(&a), duration)?;
            }
            enc.finish_into(&mut mux, VisualHandler::Video)?;
        }};
    }
    match args[2].as_str() {
        "avif" => encode!(heif_avif),
        "heic" => encode!(heif_heic),
        _ => return Err("codec".into()),
    }
    let segment = |start, duration| SequenceEdit {
        duration,
        media_time: start,
        rate: 65536,
    };
    match case {
        "clip" => mux.copy_audio_clip(&audio, id, 2048, 8016)?,
        "inside" => mux.copy_audio_clip(&audio, id, 333, 8016)?,
        "delay" => mux.copy_audio_track_with_edits(&audio, id, &[segment(Some(1024), 8016)])?,
        "gap" => mux.copy_audio_track_with_edits(
            &audio,
            id,
            &[segment(None, 960), segment(Some(1024), 7056)],
        )?,
        "splice" => mux.copy_audio_track_with_edits(
            &audio,
            id,
            &[segment(Some(1024), 4096), segment(Some(8192), 3920)],
        )?,
        "rounded" | "primed" | "fraction" | "multi" | "channels" | "tail" => {
            mux.copy_audio_track(&audio, id)?
        }
        _ => return Err("case".into()),
    };
    std::fs::write(&args[3], mux.finish()?)?;
    Ok(())
}

pub fn read(args: &[String]) -> Result<()> {
    let file = std::fs::read(&args[3])?;
    let m = SequenceMovie::parse(&file)?;
    let t = m
        .tracks()
        .iter()
        .find(|t| &t.handler == b"soun")
        .ok_or("no audio")?;
    let edits = m.audio_edits(t.id)?;
    let rows = m.samples(t.id)?;
    let mut out = std::io::stdout().lock();
    writeln!(
        out,
        "{} {} {} {} {} {} {}",
        m.timescale,
        t.timescale,
        t.track_duration,
        t.duration,
        t.descriptions().len(),
        edits.len(),
        rows.len()
    )?;
    for e in edits {
        writeln!(
            out,
            "{} {} {}",
            e.duration,
            e.media_time.map_or(-1, |x| x as i64),
            e.rate
        )?;
    }
    for s in rows {
        writeln!(
            out,
            "{} {} {} {}",
            s.dts,
            s.decode_duration,
            s.description_index,
            s.bytes.len()
        )?;
        out.write_all(s.bytes)?;
    }
    for w in m.audio_windows(t.id)? {
        writeln!(
            out,
            "{} {} {} {} {}",
            w.sample_index, w.description_index, w.pts, w.offset, w.duration
        )?;
    }
    Ok(())
}
