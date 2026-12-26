// SPDX-License-Identifier: LGPL-3.0-or-later
//! Remux fixtures with independently known lossless pixels, no stored media.
use heif_core::{
    AvifTrack, MixedTrack, SequenceConfig, SequenceDescriptions, SequencePlays, SequenceWriter,
    VisualEntry,
};
use heif_pixels::{ENCODE_COLOR, EncodeMode, Format, PlanarImage};
use heif_sequence::SequenceDecoder;
use std::{error::Error, io::Write};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn encode(codec: &str, width: u32, b: bool) -> Result<Vec<u8>> {
    macro_rules! encode {
        ($codec:ident, $open:expr) => {{
            let options = $codec::SequenceEncodingOptions {
                color: EncodeMode::Lossless,
                alpha: EncodeMode::Lossless,
                timescale: 1000,
                threads: 1,
                keyframe_interval: if codec == "avif" { 1 } else { 12 },
                plays: SequencePlays::Finite(1),
            };
            let mut encoder = $open(options)?;
            for i in 0..6 {
                let image = PlanarImage {
                    width,
                    height: 64,
                    format: Format::I420,
                    source_color: ENCODE_COLOR,
                    bytes: (0..width * 96)
                        .map(|j| (j * 5 + (j / width) * 41 + i * (13 + j % 9) + width) as u8)
                        .collect(),
                };
                encoder.push_frame(&image, None, 40)?;
            }
            encoder.finish()?
        }};
    }
    Ok(match codec {
        "avif" => encode!(heif_avif, heif_avif::SequenceEncoder::new),
        "heic" => encode!(
            heif_heic,
            (|opts| heif_heic::SequenceEncoder::with_b_frames(opts, if b { 3 } else { 0 }))
        ),
        _ => return Err("unknown codec".into()),
    })
}

pub fn fixture(args: &[String]) -> Result<()> {
    let codec = args[2].as_str();
    let case = args[4].as_str();
    let sizes = case.starts_with("resize");
    let b = codec == "heic" && case != "holes";
    let hidden: &[usize] = match case {
        "resize" => &[],
        "holes" => &[1, 2, 4],
        "future" | "resize-hidden" => &[1],
        _ => return Err("unknown remux fixture".into()),
    };
    let runs: &[usize] = if sizes { &[0, 1, 0] } else { &[0] };
    let data = [encode(codec, 64, b)?, encode(codec, 96, b)?];
    let tracks = [MixedTrack::parse(&data[0])?, MixedTrack::parse(&data[1])?];
    let configs = tracks.each_ref().map(|t| {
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
    });
    let mut w = SequenceWriter::new(
        if sizes { 96 } else { 64 },
        64,
        1000,
        SequencePlays::Finite(1),
        ENCODE_COLOR,
    )?;
    let mut ids = Vec::new();
    for (run, &id) in runs.iter().enumerate() {
        let t = &tracks[id];
        if b {
            assert_eq!(t.output_index(1), Some(4));
        }
        let mut order: Vec<_> = (0..6).filter(|i| !hidden.contains(i)).collect();
        order.sort_by_key(|&i| t.output_index(i));
        let slots: Vec<_> = (0..6).filter(|i| !hidden.contains(i)).collect();
        for i in 0..6 {
            let physical = if codec == "avif" {
                [0, 3, 1, 2, 5, 4][i]
            } else {
                i
            };
            let s = t.samples()[physical];
            ids.push(id as u32 + 1);
            if hidden.contains(&i) {
                w.push_non_output_sample(s.bytes, 40, s.is_sync)?;
            } else {
                let slot = slots[order.iter().position(|&n| n == physical).unwrap()];
                w.push_sample_at(s.bytes, 40, s.is_sync, 6 * run + slot)?;
            }
        }
    }
    std::fs::write(
        &args[3],
        w.finish_with_descriptions(
            SequenceDescriptions {
                configs: &configs[..if sizes { 2 } else { 1 }],
                indices: &ids,
            },
            None,
            None,
        )?,
    )?;
    Ok(())
}

// Report full packets (normalized only at AV1 tile boundaries), then visible
// native planes. Check seeks on both sides of every description change.
pub fn inspect(args: &[String]) -> Result<()> {
    let bytes = std::fs::read(&args[3])?;
    let mut dec = SequenceDecoder::with_track(&bytes, 0, 1, 1)?;
    let t = dec.track();
    let av1 = if args[2] == "avif" {
        Some(AvifTrack::parse(&bytes)?)
    } else {
        None
    };
    let mut out = std::io::stdout().lock();
    writeln!(
        out,
        "{} {} {} {}",
        t.samples().len(),
        t.frame_count(),
        dec.timescale(),
        t.presentation_duration()
    )?;
    for (i, s) in t.samples().iter().enumerate() {
        let (prefix, body) = if let Some(track) = &av1 {
            let (prefix, body) = track.decoder_input(i)?;
            (
                if track.description_range(i).unwrap().start == i {
                    &[][..]
                } else {
                    prefix
                },
                body,
            )
        } else {
            (&[][..], s.bytes)
        };
        let (width, height) = t.sample_dimensions(i).unwrap();
        writeln!(
            out,
            "{} {} {} {} {} {} {} {}",
            s.description_index,
            width,
            height,
            s.decode_duration,
            u8::from(s.duration == 0),
            s.bytes.len(),
            prefix.len() + body.len(),
            t.output_index(i).unwrap()
        )?;
        out.write_all(prefix)?;
        out.write_all(body)?;
    }
    let frames = dec.by_ref().collect::<std::result::Result<Vec<_>, _>>()?;
    for f in &frames {
        writeln!(
            out,
            "{} {} {} {} {} {}",
            f.sample_index,
            f.pts,
            f.duration,
            f.image.width,
            f.image.height,
            f.image.bytes.len()
        )?;
        out.write_all(&f.image.bytes)?;
    }
    for threads in [1, 4] {
        // Check the single-codec path as well as mixed-description decoding.
        macro_rules! native {
            ($codec:ident) => {{
                let mut stream = $codec::SequenceDecoder::with_playback(&bytes, threads, 1)?;
                for f in &frames {
                    let x = stream.next().unwrap()?;
                    assert_eq!(
                        (x.sample_index, x.pts, x.duration),
                        (f.sample_index, f.pts, f.duration)
                    );
                    assert_eq!(
                        (x.image.width, x.image.height),
                        (f.image.width, f.image.height)
                    );
                    assert!(x.image.bytes == f.image.bytes);
                }
                assert!(stream.next().is_none());
            }};
        }
        if av1.is_some() {
            native!(heif_avif);
        } else {
            native!(heif_heic);
        }
        let mut d = SequenceDecoder::with_track(&bytes, 0, threads, 1)?;
        for f in &frames {
            super::dynamic::same(f, &d.next().unwrap()?);
        }
        assert!(d.next().is_none());
        for (n, f) in frames.iter().enumerate().rev() {
            super::dynamic::same(f, &d.seek_frame(n as u64)?);
            super::dynamic::same(f, &d.seek_timestamp(f.pts + u64::from(f.duration) - 1)?);
            if let Some(next) = frames.get(n + 1) {
                super::dynamic::same(next, &d.next().unwrap()?);
            }
        }
    }
    Ok(())
}
