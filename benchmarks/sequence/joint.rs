// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_core::{
    AvifTrack, DepthCalibration, DepthRepresentation, DepthType, SequenceConfig,
    SequenceDescriptions, SequenceEdit, SequenceEditList, SequenceMovie, SequenceMuxer,
    SequencePlays, SequenceWriter, VisualHandler,
};
use heif_pixels::{ENCODE_COLOR, EncodeMode, Format, PlanarImage};
use std::io::Write;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn calibration() -> DepthCalibration {
    DepthCalibration {
        representation: DepthRepresentation {
            z_near: Some(1.),
            z_far: Some(8.),
            ..DepthRepresentation::new(DepthType::UniformZ)
        },
        intrinsics: None,
    }
}

pub(super) fn planes(i: usize, prem: bool) -> (PlanarImage, PlanarImage, PlanarImage) {
    let p = |format, bytes| PlanarImage {
        width: 64,
        height: 64,
        format,
        bytes,
        source_color: ENCODE_COLOR,
    };
    let alpha: Vec<_> = (0..4096).map(|j| (j * 17 + i * 59) as u8).collect();
    let mut y: Vec<_> = alpha
        .iter()
        .enumerate()
        .map(|(j, &a)| {
            let v = (7 * j + 37 * i + j / 64) as u8;
            if prem {
                ((u16::from(v) * u16::from(a) + 127) / 255) as u8
            } else {
                v
            }
        })
        .collect();
    y.resize(6144, 128);
    (
        p(Format::I420, y),
        p(Format::I400, alpha),
        p(
            Format::I400,
            (0..4096).map(|j| 255 - (j * 3 + i * 11) as u8).collect(),
        ),
    )
}

// Permute three all-intra AV1 tracks independently, with exactly the same presentation.
fn reorder(file: &[u8], mux: &mut SequenceMuxer) -> Result<()> {
    let t = AvifTrack::parse(file)?;
    let a = t.alpha_track().unwrap();
    let z = t.depth_track().unwrap();
    let mut writer = SequenceWriter::new(64, 64, 1000, SequencePlays::Finite(2), ENCODE_COLOR)?;
    for i in 0..8 {
        let c = [0, 3, 1, 2, 4, 7, 5, 6][i];
        let d = [0, 2, 1, 3, 4, 6, 5, 7][i];
        writer.push_sample_at(t.samples()[c].bytes, 20, true, c)?;
        writer.push_alpha(a.samples()[i].bytes, true)?;
        writer.push_depth_at(z.samples()[d].bytes, true, d)?;
    }
    let configs = [t.av1_config, a.av1_config, z.av1_config].map(SequenceConfig::Avif);
    let [color, alpha, depth] = configs.each_ref().map(SequenceDescriptions::single);
    writer.finish_into(mux, VisualHandler::Picture, color, Some(alpha), Some(depth))?;
    Ok(())
}

pub fn write(args: &[String]) -> Result<()> {
    let case = args[4].as_str();
    let prem = case == "prem";
    let alpha = case != "depth";
    let depth = !matches!(case, "alpha" | "prem");
    let joint = !matches!(case, "alpha" | "prem" | "depth" | "cut");
    let plays = SequencePlays::Finite(if matches!(case, "loop" | "cut") { 2 } else { 1 });
    let mut mux = SequenceMuxer::new(1000)?;
    macro_rules! encode {
        ($codec:ident, $open:expr) => {{
            let options = $codec::SequenceEncodingOptions {
                color: EncodeMode::Lossless,
                alpha: EncodeMode::Lossless,
                timescale: 1000,
                threads: 1,
                keyframe_interval: if case == "reorder" { 1 } else { 12 },
                plays,
            };
            let mut enc = $open(options)?;
            enc.set_premultiplied(prem)?;
            if case == "cut" {
                enc.set_edits(SequenceEditList::new(
                    1000,
                    &[SequenceEdit {
                        duration: 40,
                        media_time: Some(20),
                        rate: 65536,
                    }],
                    None,
                )?)?;
            }
            for i in 0..8 {
                let (c, a, z) = planes(i, prem);
                let dt = if case == "vfr" {
                    [20, 28, 12, 17, 23, 20, 20, 20][i]
                } else {
                    20
                };
                enc.push_frame_with_depth(&c, alpha.then_some(&a), depth.then_some(&z), dt)?;
            }
            if case == "reorder" {
                reorder(&enc.finish()?, &mut mux)?;
            } else {
                enc.finish_into(&mut mux, VisualHandler::Picture)?;
            }
        }};
    }
    match args[2].as_str() {
        "avif" => encode!(heif_avif, heif_avif::SequenceEncoder::new),
        "heic" => encode!(
            heif_heic,
            (|options| heif_heic::SequenceEncoder::with_gop(
                options,
                heif_heic::HevcGopOptions {
                    b_frames: if matches!(case, "b" | "v0" | "vfr" | "loop" | "cut") {
                        3
                    } else {
                        0
                    },
                    open_gop: false,
                    b_pyramid: matches!(case, "b" | "v0" | "vfr" | "loop" | "cut"),
                    ctts_version: if case == "v0" {
                        heif_core::CttsVersion::V0
                    } else {
                        heif_core::CttsVersion::V1
                    },
                }
            ))
        ),
        _ => return Err("codec".into()),
    }
    if joint {
        let source = std::fs::read(&args[5])?;
        let movie = SequenceMovie::parse(&source)?;
        mux.copy_audio_track(&movie, 2)?;
    }
    if depth {
        mux.add_depth_calibration(if alpha { 3 } else { 2 }, &calibration())?;
    }
    std::fs::write(&args[3], mux.finish()?)?;
    Ok(())
}

pub fn read(args: &[String]) -> Result<()> {
    let bytes = std::fs::read(&args[3])?;
    let d = heif_sequence::SequenceDecoder::with_track(&bytes, 0, args[4].parse()?, 2)?;
    let t = d.track();
    let movie = SequenceMovie::parse(&bytes)?;
    let mut out = std::io::stdout().lock();
    let cal = if let Some(z) = t.depth_track() {
        let info = movie.depth_calibration(z.id)?;
        if let Some(info) = info {
            assert_eq!(info, calibration());
            true
        } else {
            false
        }
    } else {
        false
    };
    writeln!(
        out,
        "{} {} {} {} {} {} {}",
        t.width,
        t.height,
        d.timescale(),
        u8::from(t.alpha_track().is_some()),
        u8::from(t.depth_track().is_some()),
        u8::from(t.is_premultiplied()),
        u8::from(cal)
    )?;
    if args[1] == "joint-rgba" {
        for result in d.into_rgba8() {
            let f = result?;
            writeln!(out, "{} {}", f.pts, f.duration)?;
            out.write_all(&f.image.rgba)?;
        }
    } else {
        for result in d {
            let f = result?;
            writeln!(out, "{} {}", f.pts, f.duration)?;
            out.write_all(&f.image.bytes)?;
            for a in [f.alpha, f.depth].into_iter().flatten() {
                out.write_all(&a.bytes)?;
            }
        }
    }
    Ok(())
}
