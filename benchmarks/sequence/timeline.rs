// SPDX-License-Identifier: LGPL-3.0-or-later
// Stitch independently coded, closed GOPs at sample 3 and 6. No recompression.
fn remux(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    use heif_core::{SequenceDescriptions, SequenceEdit, SequenceEditList, SequenceWriter};
    let a = std::fs::read(&args[4])?;
    let b = std::fs::read(&args[5])?;
    let x = SequenceDecoder::new(&a)?;
    let y = SequenceDecoder::new(&b)?;
    let tracks = [x.track(), y.track()];
    let mut lines = String::new();
    std::io::stdin().read_to_string(&mut lines)?;
    let values = lines
        .split_whitespace()
        .map(str::parse::<i64>)
        .collect::<Result<Vec<_>, _>>()?;
    let switch = args[6] == "1";
    let select = |i: usize| 1 + u32::from(switch && (3..6).contains(&i));
    let configs = tracks.map(config);
    let mut ids = Vec::new();
    let mut writer;
    if args[1] == "flatten" {
        // Controls use independent intra samples. Expand only continuous
        // timelines, never substitute a freeze frame for an empty edit.
        let src = std::fs::read(&args[3])?;
        let decoder = SequenceDecoder::new(&src)?;
        let t = decoder.track();
        writer = SequenceWriter::new(
            64,
            64,
            t.presentation_timescale(),
            SequencePlays::Finite(1),
            heif_pixels::ENCODE_COLOR,
        )?;
        let SequencePlays::Finite(count) = t.plays else {
            panic!("unbounded test")
        };
        assert!(count <= 8);
        for pass in 0..count {
            let mut pts = 0;
            for i in 0..t.pass_frame_count(pass) {
                let f = t.pass_frame_timing(pass, i).unwrap();
                assert_eq!(pts, f.pts);
                pts += u64::from(f.duration);
                let id = select(f.sample_index);
                let packet = tracks[id as usize - 1].samples()[f.sample_index];
                assert!(packet.is_sync);
                writer.push_sample(packet.bytes, f.duration, true)?;
                ids.push(id);
            }
            assert_eq!(pts, t.pass_duration(pass));
        }
    } else {
        writer = SequenceWriter::new(
            64,
            64,
            1000,
            SequencePlays::Finite(values[1].try_into()?),
            heif_pixels::ENCODE_COLOR,
        )?;
        if values.len() > 3 {
            let edits = values[3..]
                .chunks_exact(3)
                .map(|v| SequenceEdit {
                    duration: v[0] as u64,
                    media_time: u64::try_from(v[1]).ok(),
                    rate: v[2] as u32,
                })
                .collect::<Vec<_>>();
            let tail = (values[2] > 0).then_some(values[2] as u64);
            writer.set_edits(SequenceEditList::new(values[0].try_into()?, &edits, tail)?);
        }
        for i in 0..9 {
            let id = select(i);
            let packet = tracks[id as usize - 1].samples()[i];
            writer.push_sample(packet.bytes, packet.duration, packet.is_sync)?;
            ids.push(id);
        }
    }
    let file = if switch {
        writer.finish_with_descriptions(
            SequenceDescriptions {
                configs: &configs,
                indices: &ids,
            },
            None,
            None,
        )?
    } else {
        writer.finish(configs[0], None)?
    };
    let path = if args[1] == "flatten" {
        format!("{}.flat", args[3])
    } else {
        args[3].clone()
    };
    std::fs::write(path, file)?;
    Ok(())
}

fn timeline(path: &str, threads: u32) -> Result<(), Box<dyn std::error::Error>> {
    let data = std::fs::read(path)?;
    let mut decoder = SequenceDecoder::with_playback(&data, threads, 8)?;
    let track = decoder.track();
    let mut out = std::io::stdout().lock();
    writeln!(
        out,
        "{} {} {} {} {}",
        track.timescale,
        track.presentation_timescale(),
        track.presentation_duration(),
        track.tail_duration().unwrap_or(0),
        track.description_count()
    )?;
    let frames = decoder.by_ref().collect::<Result<Vec<_>, _>>()?;
    let mut cursor = decoder.into_cursor();
    let same = |f: &SequenceFrame, g: &SequenceFrame| {
        assert_eq!(
            (
                f.play_index,
                f.index,
                f.sample_index,
                f.pts,
                f.duration,
                f.image.format
            ),
            (
                g.play_index,
                g.index,
                g.sample_index,
                g.pts,
                g.duration,
                g.image.format
            )
        );
        assert!(f.image.bytes == g.image.bytes);
    };
    for (i, f) in frames.iter().enumerate().rev() {
        same(&cursor.seek_frame(i as u64)?, f);
        same(&cursor.seek_timestamp(f.pts)?, f);
        same(
            &cursor.seek_timestamp(f.pts + u64::from(f.duration) - 1)?,
            f,
        );
        if let Some(next) = frames.get(i + 1) {
            same(&cursor.next().unwrap()?, next)
        } else {
            assert!(cursor.next().is_none())
        }
        if i > 0 && f.pts > frames[i - 1].pts + u64::from(frames[i - 1].duration) {
            assert!(cursor.seek_timestamp(f.pts - 1).is_err());
        }
    }
    assert!(cursor.seek_frame(frames.len() as u64).is_err());
    let last = frames.last().unwrap();
    assert!(
        cursor
            .seek_timestamp(last.pts + u64::from(last.duration))
            .is_err()
    );
    for f in frames {
        writeln!(
            out,
            "{} {} {} {} {} {}",
            f.play_index,
            f.index,
            f.sample_index,
            f.pts,
            f.duration,
            f.image.format.bit_depth()
        )?;
        out.write_all(&f.image.bytes)?;
    }
    Ok(())
}
