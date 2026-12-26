// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_core::{DecoderBackend as B, SequenceDecodingOptions};
use heif_pixels::{ENCODE_COLOR, EncodeMode, Format, PlanarImage};
use std::{
    fs,
    io::{self, Write},
};

fn generate() -> Result<(), Box<dyn std::error::Error>> {
    for format in [Format::I420, Format::I420p10, Format::I420p12] {
        let bits = format.bit_depth();
        let image = PlanarImage {
            width: 64,
            height: 64,
            format,
            source_color: ENCODE_COLOR,
            bytes: (0..6144u16)
                .flat_map(|i| {
                    let n = (i.wrapping_mul(17) ^ (i / 23)) & ((1 << bits) - 1);
                    n.to_le_bytes().into_iter().take(format.bytes_per_sample())
                })
                .collect(),
        };
        let name = format!("still-{bits}");
        fs::write(format!("{name}.yuv"), &image.bytes)?;
        fs::write(
            format!("{name}.heic"),
            heif_heic::encode_planar(&image, EncodeMode::Lossless)?,
        )?;
        fs::write(
            format!("{name}.avif"),
            heif_avif::encode_planar(&image, EncodeMode::Lossless)?,
        )?;
    }
    Ok(())
}

fn compare(a: &PlanarImage, b: &PlanarImage) -> &'static str {
    if (a.width, a.height, a.format) != (b.width, b.height, b.format) {
        "layout"
    } else if a.bytes != b.bytes {
        "pixels"
    } else if a.source_color != b.source_color {
        "signal"
    } else {
        "same"
    }
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().collect();
    if args[1] == "generate" {
        return generate();
    }
    let backend = match args[3].as_str() {
        "ffmpeg" => B::Ffmpeg,
        "aom" => B::Libaom,
        _ => panic!("backend"),
    };
    let threads: u32 = args[4].parse()?;
    let mut out = io::stdout().lock();
    macro_rules! run {
        ($codec:ident) => {{
            use $codec as codec;
            let info = codec::decoder_info(backend)?;
            assert_eq!(info.backend, backend);
            if args[1] == "info" {
                writeln!(out, "{} {}", info.implementation, info.version)?;
                return Ok(());
            }
            let bytes = fs::read(&args[5])?;
            if args[1] == "scan" {
                let a = codec::decode_planar_with_threads(&bytes, threads);
                let b = codec::decode_planar_with_backend(&bytes, threads, backend);
                let result = match (&a, &b) {
                    (Ok(a), Ok(b)) => compare(a, b),
                    (Ok(_), Err(_)) => "default-only",
                    (Err(_), Ok(_)) => "alternative-only",
                    (Err(_), Err(_)) => "both-rejected",
                };
                writeln!(
                    out,
                    "{result}\t{}",
                    b.err().map(|e| e.to_string()).unwrap_or_default()
                )?;
            } else if args[1] == "still" {
                let img = codec::decode_planar_with_backend(&bytes, threads, backend)?;
                let rgb = codec::decode_with_backend(&bytes, threads, backend)?;
                assert!(codec::decode_with_threads(&bytes, threads)?.rgb == rgb.rgb);
                out.write_all(&img.bytes)?;
            } else {
                let opts = SequenceDecodingOptions {
                    max_plays: 2,
                    num_codec_threads: threads,
                    ignore_sequence_editlist: args[6] == "1",
                    ..Default::default()
                };
                let mut decoder = codec::SequenceDecoder::with_backend(&bytes, opts, backend)?;
                if args[1] == "track" {
                    let mut default = codec::SequenceDecoder::with_libheif_options(&bytes, opts)?;
                    let mut count = 0;
                    loop {
                        let (a, b) = match (default.next(), decoder.next()) {
                            (Some(a), Some(b)) => (a, b),
                            (None, None) => break,
                            _ => return Err("incomplete sequence".into()),
                        };
                        match (a, b) {
                            (Ok(a), Ok(b)) => {
                                assert_eq!(
                                    (a.sample_index, a.pts, a.duration),
                                    (b.sample_index, b.pts, b.duration)
                                );
                                for (left, right) in [
                                    (Some(a.image), Some(b.image)),
                                    (a.alpha, b.alpha),
                                    (a.depth, b.depth),
                                ] {
                                    match (left, right) {
                                        (Some(x), Some(y)) => assert_eq!(compare(&x, &y), "same"),
                                        (None, None) => (),
                                        _ => panic!("auxiliary layout"),
                                    }
                                }
                                count += 1;
                            }
                            (Err(_), Err(_)) => {
                                writeln!(out, "{count} rejected")?;
                                return Ok(());
                            }
                            (a, b) => panic!("output mismatch {:?} {:?}", a.err(), b.err()),
                        }
                    }
                    writeln!(out, "{count} eof")?;
                } else {
                    let mut pts = 0;
                    for frame in decoder.by_ref() {
                        let f = frame?;
                        assert_eq!(f.pts, pts);
                        pts += u64::from(f.duration);
                        out.write_all(&f.duration.to_le_bytes())?;
                        out.write_all(&f.image.bytes)?;
                        let rgb = heif_sequence::SequenceFrame {
                            play_index: f.play_index,
                            index: f.index,
                            sample_index: f.sample_index,
                            pts: f.pts,
                            duration: f.duration,
                            image: f.image,
                            premultiplied: f.premultiplied,
                            alpha: f.alpha,
                            depth: f.depth,
                        }
                        .into_rgba8()?;
                        if !args[5].contains("short-") {
                            let gray = ((f.index + 1) * 60) as u8;
                            assert!(rgb.image.rgba[..3].iter().all(|c| c.abs_diff(gray) <= 3));
                        }
                    }
                    assert!(decoder.next().is_none());
                }
            }
        }};
    }
    match args[2].as_str() {
        "heic" => run!(heif_heic),
        "avif" => run!(heif_avif),
        _ => panic!("format"),
    }
    Ok(())
}
