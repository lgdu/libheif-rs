// SPDX-License-Identifier: LGPL-3.0-or-later
use codec::{
    EncodeMode, Format, PlanarImage, SequenceDecoder, SequenceEncoder, SequenceEncodingOptions,
    SequenceFrame, SequencePlays,
};
use std::io::{Read, Write};

include!("player.rs");
include!("profile.rs");

fn pixels(f: &SequenceFrame) -> Vec<u8> {
    let mut bytes = f.image.bytes.clone();
    if let Some(a) = &f.alpha {
        bytes.extend_from_slice(&a.bytes);
    }
    bytes
}

fn add_cover(
    encoder: &mut SequenceEncoder,
    format: Format,
    mut input: impl Read,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut bytes = vec![0; codec::PlanarInfo::required_bytes(128, 64, format).unwrap()];
    input.read_exact(&mut bytes)?;
    let image = PlanarImage {
        width: 128,
        height: 64,
        source_color: heif_pixels::ENCODE_COLOR,
        format,
        bytes,
    };
    encoder.set_cover(&image, EncodeMode::Lossless)?;
    Ok(())
}

pub fn run(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    if args[1].starts_with("profile-") { return profile_case(args); }
    if args[1].starts_with("player-") { return player(args); }
    if args[1].starts_with("tracks-") { return tracks(args); }
    let path = &args[3];
    if args[1] == "remux" || args[1] == "flatten" {
        return remux(args);
    }
    if args[1] == "timeline" {
        return timeline(path, args[4].parse()?);
    }
    if args[1] == "transcode" {
        let data = std::fs::read(path)?;
        let decoder = SequenceDecoder::new(&data)?;
        let b = args.get(5).map(|x| x.parse()).transpose()?.unwrap_or(0);
        let mut encoder = open(
            SequenceEncodingOptions {
                keyframe_interval: 12,
                timescale: decoder.track().timescale,
                plays: decoder.track().plays,
                color: EncodeMode::Lossless,
                ..Default::default()
            },
            b,
            args.get(6..).unwrap_or_default(),
        )?;
        if args.len() >= 6 {
            add_cover(&mut encoder, Format::I420, std::io::stdin().lock())?;
        }
        for frame in decoder {
            let frame = frame?;
            encoder.push_frame(&frame.image, frame.alpha.as_ref(), frame.duration)?;
        }
        std::fs::write(&args[4], encoder.finish()?)?;
        return Ok(());
    }
    if args[1].starts_with("update-") {return updates(args);}
    if args[1].starts_with("annotations-") {return annotations(args);}
    if args[1].starts_with("camera-") {return camera_case(args);}
    if args[1].starts_with("regions-") {return regions(args);}
    let formats = |depth: &str| match depth {
        "8" => (Format::I420, Format::I400),
        "10" => (Format::I420p10, Format::I400p10),
        "12" => (Format::I420p12, Format::I400p12),
        _ => panic!("unsupported depth"),
    };
    let (color, mono) = formats(&args[4]);
    if args[1]=="public-depth" {return public_depth(path,args[2]=="avif");}
    if args[1].starts_with("album-") {return album(args,color,mono);}
    if args[1].starts_with("aux-") {return auxiliary(args,color,mono);}
    if args[1] == "cover" {
        let image = codec::decode_planar(&std::fs::read(path)?)?;
        assert_eq!((image.width, image.height, image.format), (128, 64, color));
        std::io::stdout().write_all(&image.bytes)?;
        return Ok(());
    }
    let alpha = (args[5] == "1").then_some(mono);
    if matches!(args[1].as_str(), "write" | "wide-source") {
        let width = if args[1]=="wide-source" {96} else {64};
        let options = SequenceEncodingOptions {
            keyframe_interval: args[6].parse()?,
            plays: match args[7].parse()? {
                0 => SequencePlays::Infinite,
                n => SequencePlays::Finite(n),
            },
            color: match args[8].parse::<i32>()? {
                -1 => EncodeMode::Lossless,
                q => EncodeMode::Lossy(q.try_into()?),
            },
            ..Default::default()
        };
        let b = args.get(9).map(|x| x.parse()).transpose()?.unwrap_or(0);
        let mut encoder = open(options, b, args.get(11..).unwrap_or_default())?;
        let mut raw = Vec::new();
        std::io::stdin().read_to_end(&mut raw)?;
        let mut raw = raw.as_slice();
        if let Some(depth) = args.get(10).filter(|d| *d != "0") {
            add_cover(&mut encoder, formats(depth).0, &mut raw)?;
        }
        while !raw.is_empty() {
            let mut dt = [0; 4];
            raw.read_exact(&mut dt)?;
            let mut plane = |format: Format| -> std::io::Result<_> {
                let mut bytes = vec![0; codec::PlanarInfo::required_bytes(width, 64, format).unwrap()];
                raw.read_exact(&mut bytes)?;
                Ok(PlanarImage {
                    width,
                    height: 64,
                    source_color: heif_pixels::ENCODE_COLOR,
                    format,
                    bytes,
                })
            };
            let picture = plane(color)?;
            let mask = alpha.map(plane).transpose()?;
            encoder.push_frame(&picture, mask.as_ref(), u32::from_le_bytes(dt))?;
        }
        std::fs::write(path, encoder.finish()?)?;
        return Ok(());
    }
    let data = std::fs::read(path)?;
    let replay = args.len() == 8;
    let passes = if replay { 2 } else { 1 };
    let mut decoder = SequenceDecoder::with_playback(&data, args[6].parse()?, passes)?;
    let t = decoder.track();
    let plays = match t.plays {
        SequencePlays::Finite(n) => n,
        SequencePlays::Infinite => u64::from(u32::MAX),
    };
    assert_eq!(t.alpha_track().is_some(), alpha.is_some());
    assert_eq!(t.duration, t.presentation_duration());
    assert_eq!(
        t.movie_duration,
        match t.plays {
            SequencePlays::Finite(n) => n * t.duration,
            SequencePlays::Infinite => u64::MAX,
        }
    );
    let sync = t
        .samples()
        .iter()
        .enumerate()
        .filter_map(|(i, s)| s.is_sync.then_some(i))
        .collect::<Vec<_>>();
    eprintln!("{sync:?}");
    let mut out = std::io::stdout().lock();
    let (w, h) = (t.width, t.height);
    writeln!(out, "{w} {h} {} {} {plays}", t.movie_timescale, t.timescale)?;
    let mut expected = Vec::new();
    let mut pts = 0;
    let n = decoder.frame_count();
    for result in &mut decoder {
        let frame = result?;
        assert_eq!(
            (frame.play_index as usize, frame.index, frame.pts),
            (expected.len() / n, expected.len() % n, pts)
        );
        assert_eq!(
            (frame.image.format, frame.image.width, frame.image.height),
            (color, w, h)
        );
        assert_eq!(frame.alpha.as_ref().map(|a| a.format), alpha);
        let data = pixels(&frame);
        out.write_all(&frame.duration.to_le_bytes())?;
        out.write_all(&data)?;
        expected.push((pts, frame.duration, data));
        pts += u64::from(frame.duration);
    }
    assert_eq!(pts, decoder.track().duration * u64::from(passes));
    if replay {
        assert_eq!(expected.len(), args[7].parse::<usize>()?);
        return Ok(());
    }
    let mut cursor = decoder.into_cursor();
    for (i, (pts, dt, bytes)) in expected.into_iter().enumerate().rev() {
        for f in [
            cursor.seek_frame(i as u64)?,
            cursor.seek_timestamp(pts + u64::from(dt) - 1)?,
        ] {
            assert_eq!((f.index, f.pts, f.duration), (i, pts, dt));
            assert!(pixels(&f) == bytes);
        }
    }
    Ok(())
}
