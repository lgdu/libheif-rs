// SPDX-License-Identifier: LGPL-3.0-or-later
#[path = "../../crates/heif-sequence/tests/inputs/jpeg.rs"]
mod fixtures;
use fixtures::{image, mixed, switched_jpeg};
use heif_core::{
    DecoderBackend as Backend, PrimaryItem, SequenceCodec, SequenceDecodeBudget, SequenceMovie,
    SequencePlays, SingleImage,
};
use heif_pixels::{ENCODE_COLOR, Format, PlanarImage};
use heif_sequence::{DecoderBackends, SequenceDecoder};
use std::{
    fs,
    io::{self, Write},
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn generate() -> Result<()> {
    for q in [0, heif_jpeg::DEFAULT_QUALITY, 90, 100] {
        fs::write(
            format!("still-rust-{q}"),
            heif_jpeg::encode_planar(&image(Format::I420, 65, 47, 0), q)?,
        )?;
    }
    for (format, label) in [
        (Format::I400, "gray"),
        (Format::I420, "420"),
        (Format::I422, "422"),
        (Format::I444, "444"),
    ] {
        let p = image(format, 65, 47, 1);
        let bytes = heif_jpeg::encode_packet(&p, 85)?;
        let scan = heif_jpeg::inspect(&bytes)?.scan;
        for (split, name) in [(0, "full"), (scan, "split")] {
            let (prefix, packet) = bytes.split_at(split);
            let data = SingleImage::Jpeg { prefix, packet }.mux_jpeg(
                65,
                47,
                format == Format::I400,
                ENCODE_COLOR,
            )?;
            fs::write(format!("still-{name}-{label}"), data)?;
        }
        let mut e = heif_jpeg::SequenceEncoder::new(
            64,
            64,
            1000,
            SequencePlays::Finite(2),
            ENCODE_COLOR,
            90,
        )?;
        for (i, dt) in [100, 250, 400].into_iter().enumerate() {
            e.push_frame(&image(format, 64, 64, i as u32), dt)?;
        }
        fs::write(format!("movie-{label}"), e.finish()?)?;
    }
    fs::write("movie-hidden", fixtures::hidden())?;
    fs::write("movie-switch", mixed(false, false))?;
    fs::write("movie-reorder", mixed(true, false))?;
    fs::write("movie-resize", switched_jpeg(false))?;
    fs::write("movie-video", switched_jpeg(true))?;
    Ok(())
}

fn dump(p: &PlanarImage, duration: u32, out: &mut impl Write) -> Result<()> {
    for n in [p.width, p.height, p.format.chroma_id() as u32, duration] {
        out.write_all(&n.to_le_bytes())?;
    }
    out.write_all(&p.bytes)?;
    Ok(())
}

fn mock(data: &[u8]) -> Result<()> {
    // The upstream fixtures contain AUD-only HEVC packets with no VPS,
    // SPS or PPS. Read the actual stsc/stsd mapping, as the mock deliberately
    // never decodes a compressed picture.
    let m = SequenceMovie::parse(data)?;
    let t = m.track(0).ok_or("track")?;
    let raw = m.samples(0)?;
    let mut work = SequenceDecodeBudget::default();
    let mut hevc = 0;
    let mut jpeg = 0;
    for sample in raw.iter().cycle().take(64) {
        let kind = t.entry(sample.description_index).ok_or("description")?.kind;
        let codec = match &kind {
            b"hvc1" => SequenceCodec::Hevc,
            b"mjpg" => {
                assert_eq!(heif_jpeg::coded_size(sample.bytes)?, (4, 4));
                SequenceCodec::Jpeg
            }
            _ => return Err("unexpected codec".into()),
        };
        if let Err(e) = work.submit(codec) {
            assert_eq!(e, heif_core::ItemError::Limit);
            assert!(work.submit(codec).is_err());
            println!("{hevc} {jpeg}");
            return Ok(());
        }
        if codec == SequenceCodec::Hevc {
            hevc += 1
        } else {
            jpeg += 1
        }
    }
    Err("missing limit".into())
}
fn main() -> Result<()> {
    let a: Vec<_> = std::env::args().collect();
    if a[1] == "generate" {
        return generate();
    }
    let data = fs::read(&a[2])?;
    if a[1] == "mock" {
        return mock(&data);
    }
    let mut out = io::stdout().lock();
    if a[1] == "packets" {
        if a[2].starts_with("movie") {
            for sample in SequenceMovie::parse(&data)?.samples(0)? {
                out.write_all(&(sample.bytes.len() as u32).to_le_bytes())?;
                out.write_all(sample.bytes)?;
            }
        } else {
            out.write_all(&PrimaryItem::parse(&data)?.data)?;
        }
        return Ok(());
    }
    let plugin = match a[3].as_str() {
        "ffmpeg" => Backend::Ffmpeg,
        "jpeg" => Backend::LibjpegTurbo,
        "auto" => Backend::Auto,
        _ => return Err("plugin".into()),
    };
    let threads = a[4].parse::<u32>()?;
    if a[2].starts_with("still") {
        dump(
            &heif_jpeg::decode_planar_with_backend(&data, plugin)?,
            0,
            &mut out,
        )?;
    } else {
        let mut d = SequenceDecoder::with_backends(
            &data,
            0,
            threads,
            2,
            DecoderBackends {
                hevc: if plugin == Backend::Ffmpeg {
                    plugin
                } else {
                    Backend::Auto
                },
                ..Default::default()
            },
        )?;
        d.set_jpeg_backend(plugin)?;
        let mut pts = 0;
        let mut records = Vec::new();
        for f in d.by_ref() {
            let f = f?;
            assert_eq!(f.pts, pts);
            pts += u64::from(f.duration);
            dump(&f.image, f.duration, &mut out)?;
            records.push(f);
        }
        assert!(d.next().is_none());
        for (n, f) in records.iter().enumerate().rev() {
            for g in [
                d.seek_frame(n as u64)?,
                d.seek_timestamp(f.pts + u64::from(f.duration) - 1)?,
            ] {
                assert_eq!(
                    (f.sample_index, f.pts, f.duration),
                    (g.sample_index, g.pts, g.duration)
                );
                assert!(
                    g.image.format == f.image.format
                        && g.image.bytes == f.image.bytes
                        && g.image.source_color == f.image.source_color
                );
            }
        }
    }
    Ok(())
}
