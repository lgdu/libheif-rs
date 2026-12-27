// SPDX-License-Identifier: LGPL-3.0-or-later
mod stream;
use heif_core::{
    AudioDescription, AudioSample, SequenceMovie, SequenceMuxer, SequencePlays, VisualHandler,
};
use heif_pixels::{ENCODE_COLOR, EncodeMode, Format, PlanarImage};
use heif_sequence::SequenceDecoder;
use std::fs;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

const DURATIONS: [u32; 8] = [20, 40, 60, 40, 20, 60, 40, 40];

fn generate(codec: &str, audio: bool) -> Result<()> {
    let mut mux = SequenceMuxer::new(48000)?;
    let mut yuv = Vec::new();
    let mut pcm = Vec::new();
    macro_rules! encode {
        ($backend:ident) => {{
            let mut enc = $backend::SequenceEncoder::new($backend::SequenceEncodingOptions {
                color: EncodeMode::Lossless,
                alpha: EncodeMode::Lossless,
                timescale: 1000,
                threads: 1,
                keyframe_interval: 1,
                plays: SequencePlays::Finite(1),
            })?;
            for (i, dt) in DURATIONS.into_iter().enumerate() {
                let bytes: Vec<_> = (0..6144)
                    .map(|j| (16 + (j * 7 + j / 64 + i * 19) % 220) as u8)
                    .collect();
                yuv.extend_from_slice(&bytes);
                let image = PlanarImage {
                    width: 64,
                    height: 64,
                    format: Format::I420,
                    bytes,
                    source_color: ENCODE_COLOR,
                };
                enc.push_frame(&image, None, dt)?;
            }
            enc.finish_into(&mut mux, VisualHandler::Video)?;
        }};
    }
    match codec {
        "av1" => encode!(heif_avif),
        "hevc" => encode!(heif_heic),
        _ => unreachable!(),
    }
    let stem = if audio {
        // Unequal packet sizes, mono S16LE. The waveform is deterministic test data.
        pcm.extend((0..15360u32).flat_map(|i| ((i * 199) as i16).to_le_bytes()));
        let packets: Vec<_> = pcm
            .chunks(2048)
            .map(|b| AudioSample::new(b, (b.len() / 2) as u32))
            .collect();
        mux.add_audio_track(48000, &[AudioDescription::pcm_s16le(48000, 1)], &packets)?;
        format!("{codec}-pcm")
    } else {
        codec.to_owned()
    };
    let flat = mux.finish()?;
    let m = SequenceMovie::parse(&flat)?;
    m.write_fragmented(3840, fs::File::create(format!("{stem}.rust.mp4"))?)?;
    fs::write(format!("{stem}.flat.mp4"), flat)?;
    fs::write(format!("{stem}.yuv"), yuv)?;
    fs::write(format!("{stem}.pcm"), pcm)?;
    Ok(())
}

fn verify(stem: &str, path: &str) -> Result<()> {
    let bytes = fs::read(path)?;
    let m = SequenceMovie::parse(&bytes)?;
    let flat = fs::read(format!("{stem}.flat.mp4"))?;
    let src = SequenceMovie::parse(&flat)?;
    assert_eq!(m.is_fragmented(), !path.ends_with("flat.mp4"));
    assert_eq!(m.tracks().len(), src.tracks().len());
    for t in m.tracks() {
        let orig = src.track(t.id).unwrap();
        let ref_samples = src.samples(t.id)?;
        let samples = m.sample_iter(t.id)?;
        assert_eq!(samples.len(), ref_samples.len());
        for (a, b) in samples.zip(ref_samples) {
            assert_eq!(
                (a.is_sync, a.description_index),
                (b.is_sync, b.description_index)
            );
            // FFmpeg's MP4 muxer removes exactly the AV1 temporal delimiter OBU.
            if path.ends_with(".ff.mp4") && stem.starts_with("av1") && t.handler == *b"vide" {
                assert_eq!(a.bytes, b.bytes.strip_prefix(&[0x12, 0]).unwrap());
            } else {
                assert_eq!(a.bytes, b.bytes);
            }
            for (x, y) in [
                (a.dts, b.dts),
                (a.pts, b.pts),
                (a.duration as u64, b.duration as u64),
                (a.decode_duration as u64, b.decode_duration as u64),
            ] {
                assert_eq!(x * u64::from(orig.timescale), y * u64::from(t.timescale));
            }
        }
    }
    if m.is_fragmented() {
        stream::verify(&bytes)?;
        let opts = heif_core::PlayerExportOptions {
            handler: VisualHandler::Video,
            ..Default::default()
        };
        let export = if stem.starts_with("av1") {
            m.avif_track(0)?.export_for_player(opts)?
        } else {
            m.heic_track(0)?.export_for_player(opts)?
        };
        assert_eq!(export.frames, 8);
        fs::write(format!("{path}.export.mp4"), export.bytes)?;
    }
    let expected = fs::read(format!("{stem}.yuv"))?;
    let mut dec = SequenceDecoder::media_once(&bytes, 0, 1)?;
    let mut times = vec![];
    let mut pts = 0;
    for (i, dt) in DURATIONS.into_iter().enumerate() {
        let f = dec.next().ok_or("early EOF")??;
        assert_eq!((f.pts, u64::from(f.duration)), (pts, u64::from(dt)));
        assert_eq!(f.image.bytes, expected[6144 * i..6144 * (i + 1)]);
        times.push(pts);
        pts += u64::from(dt);
    }
    assert!(dec.next().is_none());
    for (i, pts) in times.into_iter().enumerate().rev() {
        for f in [dec.seek_frame(i as u64)?, dec.seek_timestamp(pts)?] {
            assert_eq!(f.pts, pts);
            assert_eq!(f.image.bytes, expected[6144 * i..6144 * (i + 1)]);
        }
    }
    Ok(())
}

// Repeat one real, independently decodable AV1 keyframe to isolate table costs.
// File preparation and encoder work run outside every measured child.
fn long_video() -> Result<()> {
    use heif_core::{SequenceConfig, SequenceWriter};
    let mut enc = heif_avif::SequenceEncoder::new(heif_avif::SequenceEncodingOptions {
        color: EncodeMode::Lossless,
        alpha: EncodeMode::Lossless,
        timescale: 1000,
        threads: 1,
        keyframe_interval: 1,
        plays: SequencePlays::Finite(1),
    })?;
    let frame = PlanarImage {
        width: 64,
        height: 64,
        format: Format::I420,
        bytes: vec![128; 6144],
        source_color: ENCODE_COLOR,
    };
    enc.push_frame(&frame, None, 40)?;
    let mut single = SequenceMuxer::new(1000)?;
    enc.finish_into(&mut single, VisualHandler::Video)?;
    let file = single.finish()?;
    let source = SequenceMovie::parse(&file)?.avif_track(0)?;
    let av1 = SequenceConfig::Avif(source.sample_entry(0).unwrap().av1_config);
    let mut w = SequenceWriter::with_optional_color(64, 64, 1000, SequencePlays::Finite(1), None)?;
    for _ in 0..100_000 {
        w.push_sample(source.samples()[0].bytes, 40, true)?;
    }
    fs::write("video.mp4", w.finish(av1, None)?)?;
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().collect();
    if let [_, mode, input, output] = args.as_slice() {
        let bytes = fs::read(input)?;
        let m = SequenceMovie::parse(&bytes)?;
        let fragmented = match mode.as_str() {
            "sync" => m.to_sync_fragmented(3840)?,
            "plugin" => m.to_fragmented(1)?,
            "public-time" => m.to_fragmented((m.duration / 5).max(1))?,
            "public-sync" => m.to_sync_fragmented((m.duration / 5).max(1))?,
            _ => return Err("unknown mode".into()),
        };
        stream::verify(&fragmented)?;
        if mode.starts_with("public-") {
            let original = heif_core::PrimaryItem::parse(&bytes)?;
            let copy = heif_core::PrimaryItem::parse(&fragmented)?;
            assert_eq!(original.data, copy.data);
            assert_eq!(
                (original.kind, original.width, original.height),
                (copy.kind, copy.width, copy.height)
            );
            assert_eq!(original.hevc_config, copy.hevc_config);
            assert_eq!(original.av1_config, copy.av1_config);
            let movie = SequenceMovie::parse(&fragmented)?;
            assert_eq!((movie.timescale, movie.duration), (m.timescale, m.duration));
            assert_eq!(movie.tracks().len(), 1);
            let id = movie.tracks()[0].id;
            let a = m.sample_iter(id)?;
            let b = movie.sample_iter(id)?;
            assert_eq!(a.len(), b.len());
            println!(
                "{} {} {}",
                movie.sample_chunk_starts(id)?.len(),
                b.len(),
                copy.data.len()
            );
            for (x, y) in a.zip(b) {
                assert_eq!(x.bytes, y.bytes);
                assert_eq!(
                    (x.dts, x.decode_duration, x.pts, x.duration, x.is_sync),
                    (y.dts, y.decode_duration, y.pts, y.duration, y.is_sync)
                );
            }
        }
        fs::write(output, fragmented)?;
        return Ok(());
    }
    if args.get(1).map(String::as_str) == Some("long") {
        return long_video();
    }
    if args.len() == 1 {
        for codec in ["hevc", "av1"] {
            for audio in [false, true] {
                generate(codec, audio)?;
            }
        }
        Ok(())
    } else {
        verify(&args[1], &args[2])
    }
}
