// SPDX-License-Identifier: LGPL-3.0-or-later
fn profile_case(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    use heif_core::{SequenceDecodingOptions, VisualHandler};
    use heif_pixels::{
        ChromaDownsampling, ChromaUpsampling, ENCODE_COLOR, SequenceContentKind, SequenceGop,
        SequenceProfile,
    };
    use std::io::BufRead;
    let path = &args[3];
    let depth = args[4].parse::<u8>()?;
    let alpha = args[5] == "1";
    let mode = args[6].as_str();
    let limited = heif_core::Nclx {
        full_range: false,
        ..ENCODE_COLOR
    };
    if args[1] == "profile-copy" {
        let mut dst = SequenceProfile {
            version: depth,
            ..Default::default()
        };
        if let Ok(version) = mode.parse() {
            let mut src = SequenceProfile {
                version,
                output_nclx_profile: Some(limited),
                gop_structure: SequenceGop::Unrestricted,
                keyframe_distance_min: 2,
                keyframe_distance_max: 7,
                save_alpha_channel: false,
                content_kind: SequenceContentKind::Video,
                ..Default::default()
            };
            src.color_conversion_options.downsampling = ChromaDownsampling::Nearest;
            src.color_conversion_options.upsampling = ChromaUpsampling::Nearest;
            src.color_conversion_options
                .only_use_preferred_chroma_algorithm = true;
            dst.copy_from(Some(&src));
        } else {
            dst.copy_from(None);
        }
        let c = dst.color_conversion_options;
        println!(
            "{} {} {} {} {} {} {} {} {} {} {}",
            dst.version,
            u8::from(dst.output_nclx_profile.is_some()),
            c.version,
            c.downsampling as u8,
            c.upsampling as u8,
            u8::from(c.only_use_preferred_chroma_algorithm),
            dst.gop_structure as u8,
            dst.keyframe_distance_min,
            dst.keyframe_distance_max,
            u8::from(dst.save_alpha_channel),
            dst.content_kind as u8
        );
        return Ok(());
    }
    if args[1] == "profile-read" {
        let data = std::fs::read(path)?;
        let decoder = SequenceDecoder::with_libheif_options(
            &data,
            SequenceDecodingOptions {
                num_codec_threads: 1,
                ignore_sequence_editlist: true,
                ..Default::default()
            },
        )?;
        let track = decoder.track();
        assert_eq!(track.alpha_track().is_some(), alpha);
        let handler = std::str::from_utf8(&track.handler)?;
        println!("{handler} {}", track.timescale);
        eprintln!(
            "{:?}",
            track
                .samples()
                .iter()
                .enumerate()
                .filter_map(|(i, s)| s.is_sync.then_some(i))
                .collect::<Vec<_>>()
        );
        let mut out = std::io::stdout().lock();
        for f in decoder {
            let frame = f?;
            let c = frame.image.source_color;
            writeln!(
                out,
                "{} {} {} {}",
                c.primaries,
                c.transfer,
                c.matrix,
                u8::from(c.full_range)
            )?;
            out.write_all(&frame.duration.to_le_bytes())?;
            out.write_all(&pixels(&frame))?;
        }
        return Ok(());
    }
    let (format, mono, full) = match depth {
        8 => (Format::I420, Format::I400, Format::I444),
        10 => (Format::I420p10, Format::I400p10, Format::I444p10),
        12 => (Format::I420p12, Format::I400p12, Format::I444p12),
        _ => return Err("depth".into()),
    };
    let mut p = SequenceProfile::default();
    let handler = if matches!(mode, "video" | "image-on-video") {
        VisualHandler::Video
    } else {
        VisualHandler::Picture
    };
    match mode {
        "v1" | "v2" | "drop" => {
            p.version = if mode == "v1" {
                1
            } else if mode == "v2" {
                2
            } else {
                3
            };
            p.save_alpha_channel = false;
            p.content_kind = SequenceContentKind::Video;
        }
        "image-on-video" => p.content_kind = SequenceContentKind::ImageSequence,
        "intra" => p.gop_structure = SequenceGop::IntraOnly,
        "bounded" | "unrestricted" => {
            p.keyframe_distance_min = 2;
            p.keyframe_distance_max = 4;
            if mode == "unrestricted" {
                p.gop_structure = SequenceGop::Unrestricted;
            }
        }
        "limited" => p.output_nclx_profile = Some(limited),
        "nearest" => p.color_conversion_options.downsampling = ChromaDownsampling::Nearest,
        "null" | "default" | "video" | "average" => (),
        _ => return Err("unknown profile".into()),
    }
    let opts = SequenceEncodingOptions {
        color: EncodeMode::Lossless,
        ..SequenceEncodingOptions::libheif_defaults()
    };
    let enc_profile = (mode != "null").then_some(&p);
    let mut e = SequenceEncoder::with_profile(opts, handler, enc_profile)?;
    let convert = matches!(mode, "average" | "nearest");
    if convert {
        e.set_output_format(format)?;
    }
    let mut input = std::io::stdin().lock();
    let mut dt = [0; 4];
    while !input.fill_buf()?.is_empty() {
        input.read_exact(&mut dt)?;
        let mut plane = |format| -> std::io::Result<PlanarImage> {
            let mut bytes = vec![0; codec::PlanarInfo::required_bytes(64, 64, format).unwrap()];
            input.read_exact(&mut bytes)?;
            Ok(PlanarImage {
                bytes,
                format,
                width: 64,
                height: 64,
                source_color: ENCODE_COLOR,
            })
        };
        let image = plane(if convert { full } else { format })?;
        let mask = alpha.then(|| plane(mono)).transpose()?;
        e.push_frame(&image, mask.as_ref(), u32::from_le_bytes(dt))?;
    }
    std::fs::write(path, e.finish()?)?;
    Ok(())
}
