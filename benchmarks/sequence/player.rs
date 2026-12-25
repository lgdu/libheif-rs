// SPDX-License-Identifier: LGPL-3.0-or-later
// Public inputs are single-description, 8-bit I420, without composition offsets.
// Read by track ID so a thumbnail or an independent cover cannot stand in for it.
fn player(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    use heif_core::{
        SequenceDescriptions, SequenceEdit, SequenceEditList, SequenceMuxer, SequenceWriter,
        VisualHandler,
    };
    let data = std::fs::read(&args[3])?;
    let id = args[4].parse()?;
    let (threads, max_plays) = if args[1] == "player-read" {
        (args[5].parse()?, args[6].parse()?)
    } else {
        (1, 1)
    };
    let mut decoder = SequenceDecoder::with_track(&data, id, threads, max_plays)?;
    let t = decoder.track();
    assert_eq!(t.id, id);
    if args[1] == "player-read" {
        let mut out = std::io::stdout().lock();
        let plays = match t.plays {
            SequencePlays::Infinite => 0,
            SequencePlays::Finite(n) => n,
        };
        writeln!(
            out,
            "{} {} {} {} {} {} {}",
            t.width,
            t.height,
            t.presentation_timescale(),
            plays,
            t.presentation_duration(),
            t.samples().len(),
            std::str::from_utf8(&t.handler)?
        )?;
        for frame in decoder.by_ref() {
            let f = frame?;
            assert_eq!(f.image.format, Format::I420);
            writeln!(
                out,
                "{} {} {} {} {}",
                f.play_index,
                f.sample_index,
                f.pts,
                f.duration,
                u8::from(f.alpha.is_some())
            )?;
            out.write_all(&f.image.bytes)?;
            if let Some(mask) = f.alpha {
                assert_eq!(mask.format, Format::I400);
                out.write_all(&mask.bytes)?;
            }
        }
        return Ok(());
    }
    let handler = match args[5].as_str() {
        "pict" => VisualHandler::Picture,
        "vide" => VisualHandler::Video,
        _ => return Err("unknown handler".into()),
    };
    let mut plan = String::new();
    std::io::stdin().read_to_string(&mut plan)?;
    let values = plan
        .split_whitespace()
        .map(str::parse::<i64>)
        .collect::<Result<Vec<_>, _>>()?;
    // Expanded control stores two independent six-frame runs, no edit list.
    // Only used for the two fixed, non-reordered sources starting at a sync.
    let expanded = values == [0];
    let plays = if expanded {
        SequencePlays::Finite(1)
    } else {
        SequencePlays::Finite(values[0].try_into()?)
    };
    let mut mux = SequenceMuxer::new(t.timescale)?;
    // Preserve P10.18's historical control bytes. P10.20 fixtures retain
    // absent nclx so the original coded range and matrix stay authoritative.
    let color = if args[1] == "player-fixture" {
        t.color
    } else {
        Some(t.color.unwrap_or(heif_pixels::ENCODE_COLOR))
    };
    let mut writer = SequenceWriter::with_optional_color(
        t.width.try_into()?,
        t.height.try_into()?,
        t.timescale,
        plays,
        color,
    )?;
    if values.len() > 1 {
        let edits: Vec<_> = values[1..]
            .chunks_exact(2)
            .map(|v| SequenceEdit {
                duration: v[0] as u64,
                media_time: u64::try_from(v[1]).ok(),
                rate: 1 << 16,
            })
            .collect();
        writer.set_edits(SequenceEditList::new(t.timescale, &edits, None)?);
    }
    assert_eq!(t.description_count(), 1);
    let count = if expanded { 6 } else { t.samples().len() };
    for _ in 0..if expanded { 2 } else { 1 } {
        assert!(t.samples()[0].is_sync);
        for sample in &t.samples()[..count] {
            writer.push_sample(sample.bytes, sample.duration, sample.is_sync)?;
        }
        if let Some(alpha) = t.alpha_track() {
            assert_eq!(alpha.description_count(), 1);
            assert!(alpha.samples()[0].is_sync);
            writer.set_premultiplied(t.is_premultiplied());
            for sample in &alpha.samples()[..count] {
                writer.push_alpha(sample.bytes, sample.is_sync)?;
            }
        }
    }
    let mask = t.alpha_track().map(config);
    writer.finish_into(
        &mut mux,
        handler,
        SequenceDescriptions::single(&config(t)),
        mask.as_ref().map(SequenceDescriptions::single),
        None,
    )?;
    std::fs::write(&args[6], mux.finish()?)?;
    Ok(())
}
