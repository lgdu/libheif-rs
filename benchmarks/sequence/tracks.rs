// SPDX-License-Identifier: LGPL-3.0-or-later
fn tracks(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    use heif_core::{MetadataSample, SequenceMovie, SequenceMuxer, VisualHandler};
    let path = &args[3];
    let mut out = std::io::stdout().lock();
    if args[1] == "tracks-write" {
        let format = match args[4].as_str() {
            "8" => Format::I420,
            "10" => Format::I420p10,
            "12" => Format::I420p12,
            _ => unreachable!(),
        };
        let layout = args[5].parse::<usize>()?;
        let mut movie = SequenceMuxer::new(1000)?;
        let mut input = std::io::stdin().lock();
        let mut read = |n| -> std::io::Result<_> {
            let mut dt = [0; 4];
            input.read_exact(&mut dt)?;
            let mut bytes = vec![0; n];
            input.read_exact(&mut bytes)?;
            Ok((u32::from_le_bytes(dt), bytes))
        };
        let mut targets = Vec::new();
        for i in 0..=layout / 2 {
            let handler = if (layout + i) % 2 == 0 {
                VisualHandler::Picture
            } else {
                VisualHandler::Video
            };
            let mut enc = SequenceEncoder::new(SequenceEncodingOptions {
                keyframe_interval: 3,
                color: EncodeMode::Lossless,
                ..Default::default()
            })?;
            for _ in 0..6 {
                let (dt, bytes) = read(codec::PlanarInfo::required_bytes(64, 64, format).unwrap())?;
                enc.push_frame(
                    &PlanarImage {
                        format,
                        width: 64,
                        height: 64,
                        source_color: heif_pixels::ENCODE_COLOR,
                        bytes,
                    },
                    None,
                    dt,
                )?;
            }
            targets.push(enc.finish_into(&mut movie, handler)?);
        }
        let data = [read(3)?, read(4)?, read(5)?];
        let samples = data.each_ref().map(|(dt, bytes)| MetadataSample {
            bytes,
            duration: *dt,
        });
        let meta = movie.add_uri_track("urn:example:heif:telemetry", 2000, &samples)?;
        for target in targets {
            movie.add_reference(meta, *b"cdsc", target)?;
        }
        movie.add_reference(1, *b"xref", meta)?;
        std::fs::write(path, movie.finish()?)?;
        return Ok(());
    }
    let file = std::fs::read(path)?;
    let movie = SequenceMovie::parse(&file)?;
    if args[1] == "tracks-read" {
        writeln!(
            out,
            "{} {} {} {}",
            movie.timescale,
            movie.duration,
            movie.track(0).unwrap().id,
            movie.tracks().len()
        )?;
        for t in movie.tracks() {
            let id = t.id;
            let samples = movie.samples(id)?;
            let entry = t.entry(samples[0].description_index).unwrap();
            write!(
                out,
                "t {id} {} {} {}",
                u32::from_be_bytes(t.handler),
                t.timescale,
                u32::from_be_bytes(entry.kind)
            )?;
            if let Some(uri) = entry.uri {
                write!(out, " {uri}")?;
            }
            writeln!(out)?;
            for edge in t.references() {
                assert!(
                    movie
                        .referring_tracks(edge.target, edge.kind)
                        .any(|n| n == id)
                );
                writeln!(
                    out,
                    "r {id} {} {}",
                    u32::from_be_bytes(edge.kind),
                    edge.target
                )?;
            }
            let mut elapsed = 0;
            for s in samples {
                assert_eq!(
                    (s.dts, s.pts, s.decode_duration),
                    (elapsed, elapsed, s.duration)
                );
                elapsed += u64::from(s.duration);
                writeln!(out, "s {id} {} {}", s.duration, s.bytes.len())?;
                out.write_all(s.bytes)?;
            }
            assert_eq!(elapsed, t.duration);
        }
        for t in movie.tracks().iter().filter(|t| &t.handler == b"meta") {
            assert!(SequenceDecoder::with_track(&file, t.id, 1, 1).is_err());
        }
        if movie
            .tracks()
            .iter()
            .filter(|t| matches!(&t.handler, b"pict" | b"vide"))
            .count()
            > 1
        {
            assert!(SequenceDecoder::new(&file).is_err());
        }
        assert!(SequenceDecoder::with_track(&file, u32::MAX, 1, 1).is_err());
        assert_eq!(
            SequenceDecoder::with_track(&file, 0, 1, 1)?.track().id,
            movie.track(0).unwrap().id
        );
    } else {
        let id = args[5].parse()?;
        let mut decoder = SequenceDecoder::with_track(&file, id, args[6].parse()?, 1)?;
        let t = decoder.track();
        assert_eq!((t.id, t.handler), (id, movie.track(id).unwrap().handler));
        let SequencePlays::Finite(plays) = t.plays else {
            return Err("unexpected infinite playback".into());
        };
        writeln!(
            out,
            "{} {} {} {} {plays}",
            t.width, t.height, t.movie_timescale, t.timescale
        )?;
        let frames = decoder.by_ref().collect::<Result<Vec<_>, _>>()?;
        let mut cursor = decoder.into_cursor();
        for (i, f) in frames.iter().enumerate() {
            out.write_all(&f.duration.to_le_bytes())?;
            out.write_all(&f.image.bytes)?;
            for g in [
                cursor.seek_frame(i as u64)?,
                cursor.seek_timestamp(f.pts + u64::from(f.duration) - 1)?,
            ] {
                assert_eq!((g.pts, g.index, g.duration), (f.pts, i, f.duration));
                assert!(g.image.bytes == f.image.bytes);
            }
        }
    }
    Ok(())
}
