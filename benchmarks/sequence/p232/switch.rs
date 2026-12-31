// SPDX-License-Identifier: LGPL-3.0-or-later
//! Reuse the two actual FATE IDR/P pairs. Never recompress the pictures.
use heif_core::{
    PlayerExportOptions, SequenceConfig, SequenceDescriptions, SequenceMovie, SequencePlays,
    SequenceWriter, VisualHandler,
};
use heif_sequence::SequenceDecoder;
use std::{fs, path::Path};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn main() -> Result<()> {
    let args = std::env::args_os().collect::<Vec<_>>();
    let src = fs::read(&args[1])?;
    let dest = Path::new(&args[2]);
    let movie = SequenceMovie::parse(&src)?;
    let track = movie.heic_track(0)?;
    let expected =
        SequenceDecoder::with_track(&src, 0, 1, 1)?.collect::<std::result::Result<Vec<_>, _>>()?;
    for (i, frame) in expected.iter().enumerate() {
        let f = &frame.image;
        assert_eq!(f.bytes.len(), f.width as usize * f.height as usize * 3 / 2);
        fs::write(dest.join(format!("base-{i}.yuv")), &f.bytes)?;
    }
    for (i, rgba) in SequenceDecoder::with_track(&src, 0, 1, 1)?
        .into_rgba8()
        .enumerate()
    {
        fs::write(dest.join(format!("base-{i}.rgba")), rgba?.image.rgba)?;
    }
    // Both sync pictures have their own parameter sets. Extract each with
    // its active description, never the first hvcC for the whole track.
    for i in [0, 2] {
        let cfg = track.sample_entry(i).unwrap();
        let data = track.samples()[i].bytes;
        assert!(track.samples()[i].is_sync && cfg.is_irap(data)?);
        let mut annex = Vec::new();
        for nal in cfg.config_nals() {
            annex.extend([0, 0, 0, 1]);
            annex.extend_from_slice(nal);
        }
        // Keep an independently decodable IDR control as well as the complete
        // two-picture sequence needed to enter at the final P picture.
        assert!(!track.samples()[i + 1].is_sync);
        for (name, mut data) in [("sync", data), ("pair", track.samples()[i + 1].bytes)] {
            while !data.is_empty() {
                let (len, rest) = data.split_at(cfg.nal_length_size);
                let size = len.iter().fold(0usize, |n, b| n * 256 + usize::from(*b));
                let (nal, rest) = rest.split_at(size);
                annex.extend([0, 0, 0, 1]);
                annex.extend_from_slice(nal);
                data = rest;
            }
            fs::write(dest.join(format!("{name}-{i}.hevc")), &annex)?;
        }
    }
    let configs = [0, 2].map(|i| SequenceConfig::Heic(track.sample_entry(i).unwrap().hevc_config));
    let mut writer =
        SequenceWriter::with_optional_color(128, 256, 25, SequencePlays::Finite(1), track.color)?;
    let mut indices = Vec::new();
    for i in 0..12 {
        let s = track.samples()[i % 4];
        writer.push_sample(s.bytes, s.decode_duration, s.is_sync)?;
        indices.push(s.description_index);
    }
    let multi = writer.finish_with_handler(
        VisualHandler::Video,
        SequenceDescriptions {
            configs: &configs,
            indices: &indices,
        },
        None,
        None,
    )?;
    let opts = PlayerExportOptions {
        handler: VisualHandler::Video,
        ..Default::default()
    };
    for (name, data) in [("pair", &src), ("switches", &multi)] {
        let m = SequenceMovie::parse(data)?;
        let visual = m.heic_track(0)?;
        let inline = visual.export_for_player_in_band(opts)?;
        let bounded = PlayerExportOptions {
            max_media_bytes: inline.media_bytes - 1,
            ..opts
        };
        assert!(visual.export_for_player_in_band(bounded).is_err());
        let imported = SequenceMovie::parse(&inline.bytes)?;
        let display = imported.heic_track(0)?;
        assert_eq!(display.description_count(), 1);
        assert!(display.samples().iter().all(|s| s.description_index == 1));
        assert_eq!(
            display
                .samples()
                .iter()
                .map(|s| s.bytes.len())
                .sum::<usize>(),
            inline.media_bytes
        );
        let flat = display.export_for_player(opts)?;
        let restored = SequenceMovie::parse(&flat.bytes)?;
        let rebuilt = restored.heic_track(0)?;
        assert_eq!(rebuilt.description_count(), 2);
        for (before, after) in visual.samples().iter().zip(rebuilt.samples()) {
            assert_eq!(before.bytes, after.bytes);
            assert_eq!(
                (before.is_sync, before.dts, before.pts, before.duration),
                (after.is_sync, after.dts, after.pts, after.duration)
            );
        }
        for (method, movie) in [
            ("stsd", data),
            ("hev1", &inline.bytes),
            ("hvc1", &flat.bytes),
        ] {
            let physical = SequenceMovie::parse(movie)?;
            for (cut, file) in [
                ("flat", movie.as_slice()),
                ("time", &physical.to_fragmented(1)?),
                ("sync", &physical.to_joint_sync_fragmented(1)?),
            ] {
                let parsed = SequenceMovie::parse(file)?;
                let typed = parsed.heic_track(0)?;
                assert_eq!(typed.samples().len(), visual.samples().len());
                let mut seq = SequenceDecoder::with_track(file, 0, 1, 1)?;
                let mut parallel = SequenceDecoder::with_track(file, 0, 4, 1)?;
                for i in 0..typed.samples().len() {
                    let a = seq.next().unwrap()?;
                    let b = parallel.next().unwrap()?;
                    let reference = &expected[i % 4];
                    for f in [a, b] {
                        assert_eq!(
                            (f.image.width, f.image.height),
                            typed.sample_dimensions(i).unwrap()
                        );
                        assert_eq!((f.pts, f.duration), (i as u64, 1));
                        assert!(f.image.bytes == reference.image.bytes);
                    }
                }
                assert!(seq.next().is_none() && parallel.next().is_none());
                for i in (0..typed.samples().len()).rev() {
                    let reference = &expected[i % 4].image.bytes;
                    for d in [&mut seq, &mut parallel] {
                        assert!(d.seek_frame(i as u64)?.image.bytes == *reference);
                        assert!(d.seek_timestamp(i as u64)?.image.bytes == *reference);
                    }
                }
                fs::write(dest.join(format!("{name}-{method}-{cut}.mp4")), file)?;
            }
        }
    }
    Ok(())
}
