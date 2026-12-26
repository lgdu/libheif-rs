// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_core::{PrimaryItem, SequencePlays};
use heif_j2k::{
    DecoderBackend, EncodeMode, Encoder, Format::*, HtOptions, Jpeg2000Track, PlanarImage,
    SequenceEncoder,
};
use heif_pixels::{ENCODE_COLOR, PlanarInfo};
use heif_sequence::SequenceDecoder;
use std::{
    env,
    fs::{self, File},
    io::Write,
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn encode(args: &[String]) -> Result<()> {
    let movie = args[2] != "still";
    let count = if args[2] == "movie" { 3 } else { 1 };
    let w: u16 = args[4].parse()?;
    let h: u16 = args[5].parse()?;
    let id: usize = args[6].parse()?;
    let depth: usize = args[7].parse()?;
    let lossless = args[8] == "lossless";
    let encoder = if args[8] == "default" && args[3] == "j2k" {
        Encoder::default()
    } else if args[3] == "ht" || args[3].starts_with("ht-") {
        Encoder::OpenJph(HtOptions {
            lossless,
            decompositions: args[3].strip_prefix("ht-").unwrap_or("5").parse()?,
            ..Default::default()
        })
    } else {
        Encoder::OpenJpeg(if lossless {
            EncodeMode::Lossless
        } else {
            EncodeMode::Lossy(70)
        })
    };
    let format = [
        [I400, I400p10, I400p12],
        [I420, I420p10, I420p12],
        [I422, I422p10, I422p12],
        [I444, I444p10, I444p12],
    ][id][(depth - 8) / 2];
    let raw = fs::read("raw")?;
    let len = PlanarInfo::required_bytes(w.into(), h.into(), format).ok_or("size")?;
    assert_eq!(raw.len(), len * count);
    let image = |n: usize| PlanarImage {
        width: w.into(),
        height: h.into(),
        format,
        source_color: ENCODE_COLOR,
        bytes: raw[n * len..(n + 1) * len].to_owned(),
    };
    let data = if movie {
        let mut e = SequenceEncoder::new(
            w,
            h,
            1000,
            SequencePlays::Finite(if count == 3 { 2 } else { 1 }),
            ENCODE_COLOR,
            encoder,
        )?;
        for (i, d) in [100, 250, 400].into_iter().take(count).enumerate() {
            e.push_frame(&image(i), d)?;
        }
        e.finish()?
    } else {
        heif_j2k::encode_planar(&image(0), encoder)?
    };
    fs::write(&args[9], data)?;
    Ok(())
}
fn dump(out: &mut File, p: &PlanarImage, dt: u32) -> Result<()> {
    for n in [
        p.width,
        p.height,
        p.format.chroma_id().into(),
        p.format.bit_depth().into(),
        dt,
    ] {
        out.write_all(&n.to_le_bytes())?;
    }
    out.write_all(&p.bytes)?;
    Ok(())
}
fn decode(args: &[String]) -> Result<()> {
    let data = fs::read(&args[4])?;
    let backend = match args[3].as_str() {
        "openjpeg" => DecoderBackend::OpenJpeg,
        "ffmpeg" => DecoderBackend::Ffmpeg,
        _ => return Err("backend".into()),
    };
    let mut out = File::create(&args[5])?;
    let mut packet = File::create(format!("{}.packet", args[4]))?;
    if args[2] != "still" {
        let t = Jpeg2000Track::parse(&data)?;
        for sample in t.samples() {
            packet.write_all(sample.bytes)?;
        }
        let mut d = SequenceDecoder::with_track(&data, 0, 1, 2)?;
        d.set_j2k_backend(backend)?;
        let records = d.by_ref().collect::<std::result::Result<Vec<_>, _>>()?;
        for (n, f) in records.iter().enumerate() {
            dump(&mut out, &f.image, f.duration)?;
            for g in [
                d.seek_frame(n as u64)?,
                d.seek_timestamp(f.pts + u64::from(f.duration) - 1)?,
            ] {
                assert_eq!(
                    (f.sample_index, f.pts, f.duration),
                    (g.sample_index, g.pts, g.duration)
                );
                assert!(
                    f.image.format == g.image.format
                        && f.image.bytes == g.image.bytes
                        && f.image.source_color == g.image.source_color
                );
            }
        }
    } else {
        packet.write_all(&PrimaryItem::parse(&data)?.data)?;
        dump(
            &mut out,
            &heif_j2k::decode_planar_with_backend(&data, backend)?,
            0,
        )?;
    }
    Ok(())
}
fn main() {
    if let Err(e) = run() {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
fn run() -> Result<()> {
    let args: Vec<_> = env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("split") => {
            let file = fs::read(&args[2])?;
            let track = Jpeg2000Track::parse(&file)?;
            for (i, sample) in track.samples().iter().enumerate() {
                let header = track.sample_entry(i).ok_or("sample entry")?.header;
                let still = heif_core::SingleImage::Jpeg2000 {
                    header,
                    packet: sample.bytes,
                }
                .mux_jpeg2000(track.sample_color(i).unwrap_or(ENCODE_COLOR))?;
                assert_eq!(PrimaryItem::parse(&still)?.data.as_ref(), sample.bytes);
                fs::write(format!("frame-{i}"), still)?;
            }
            Ok(())
        }
        Some("encode") => encode(&args),
        Some("decode") => decode(&args),
        _ => {
            for info in heif_j2k::available_decoders() {
                println!("{info:?}");
            }
            Ok(())
        }
    }
}
