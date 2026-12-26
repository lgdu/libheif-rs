// SPDX-License-Identifier: LGPL-3.0-or-later
//! Bounded fixtures for the native libheif comparison. Pixel files never leave the work directory.
mod nal_worker;
use heif_avc::{EncoderOptions, SequenceEncoder};
use heif_core::{AvcEntry, AvcTrack, DecoderBackend, PrimaryItem, SequencePlays};
use heif_pixels::{ENCODE_COLOR, Format::*, PlanarImage, PlanarInfo};
use nal_worker::*;
use std::{
    env,
    fs::{self, File},
    io::Write,
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn encode(a: &[String]) -> Result<()> {
    let w: u16 = a[4].parse()?;
    let h: u16 = a[5].parse()?;
    let c: usize = a[6].parse()?;
    let depth: usize = a[7].parse()?;
    let format = [
        [I400, I400p10],
        [I420, I420p10],
        [I422, I422p10],
        [I444, I444p10],
    ][c][(depth - 8) / 2];
    let raw = fs::read("raw")?;
    let n = PlanarInfo::required_bytes(w.into(), h.into(), format).ok_or("layout")?;
    let image = |i: usize| PlanarImage {
        width: w.into(),
        height: h.into(),
        format,
        source_color: ENCODE_COLOR,
        bytes: raw[i * n..(i + 1) * n].to_vec(),
    };
    let mut opts = EncoderOptions::default();
    match a[8].as_str() {
        "lossless" => opts.lossless = true,
        "default" => (),
        value => opts.quality = value.parse()?,
    }
    let file = if a[2] == "movie" {
        let durations = a[10]
            .split(',')
            .map(str::parse::<u32>)
            .collect::<std::result::Result<Vec<_>, _>>()?;
        assert_eq!(raw.len(), n * durations.len());
        opts.keyint = if a[3] == "intra" { 1 } else { a[12].parse()? };
        opts.bframes = if matches!(a[3].as_str(), "b" | "b-safe") {
            2
        } else {
            0
        };
        opts.b_subpartitions = a[3] == "b";
        // Match the values passed by libheif's track_visual.cc to its x264 plugin.
        opts.fps_num = durations[0];
        opts.fps_den = 1000;
        let mut e = SequenceEncoder::new(
            w,
            h,
            1000,
            SequencePlays::Finite(a[11].parse()?),
            ENCODE_COLOR,
            opts,
        )?;
        for (i, dt) in durations.into_iter().enumerate() {
            e.push_frame(&image(i), dt)?;
        }
        e.finish()?
    } else {
        assert_eq!(raw.len(), n);
        heif_avc::encode_planar(&image(0), opts)?
    };
    fs::write(&a[9], file)?;
    Ok(())
}

// Report sync flags and display permutation independently of native decoder output.
// Export Annex B from the exact samples for a third check with the FFmpeg CLI.
fn inspect(data: &[u8], movie: bool, name: &str) -> Result<()> {
    let mut annex = File::create(format!("{name}.h264"))?;
    let mut summary = File::create(format!("{name}.index"))?;
    let mut packet = File::create(format!("{name}.packet"))?;
    if movie {
        let t = AvcTrack::parse(data)?;
        assert_eq!(t.timescale, 1000);
        for (i, s) in t.samples().iter().enumerate() {
            let entry = t.sample_entry(i).ok_or("description")?;
            let idr = entry.is_idr(s.bytes)?;
            writeln!(
                summary,
                "{} {} {} {} {} {} {}",
                i,
                t.output_index(i).ok_or("rank")?,
                s.pts,
                s.duration,
                u8::from(s.is_sync),
                u8::from(idr),
                entry.nal_length_size
            )?;
            packet.write_all(s.bytes)?;
            annex.write_all(&entry.annex_b(s.bytes, i == 0 || idr)?)?;
        }
    } else {
        let item = PrimaryItem::parse(data)?;
        let entry = AvcEntry::parse(item.avc_config.ok_or("avcC")?)?;
        assert!(entry.is_idr(&item.data)?);
        writeln!(summary, "0 0 0 0 1 1 {}", entry.nal_length_size)?;
        packet.write_all(&item.data)?;
        annex.write_all(&entry.annex_b(&item.data, true)?)?;
    }
    Ok(())
}

fn backend(id: &str) -> DecoderBackend {
    match id {
        "openh264" => DecoderBackend::OpenH264,
        "ffmpeg" => DecoderBackend::Ffmpeg,
        _ => panic!("unknown decoder"),
    }
}

fn decode(a: &[String]) -> Result<()> {
    let bytes = fs::read(&a[4])?;
    let decoder = backend(&a[3]);
    let mut out = File::create(&a[5])?;
    if a[2] == "still" {
        return dump(
            &mut out,
            &heif_avc::decode_planar_with_backend(&bytes, decoder)?,
            0,
        );
    }
    let mut d = heif_avc::SequenceDecoder::with_backend(&bytes, 1, 2, decoder)?;
    let frames = d.by_ref().collect::<std::result::Result<Vec<_>, _>>()?;
    assert!(!frames.is_empty() && d.next().is_none());
    let mut pts = 0;
    for f in &frames {
        assert_eq!(f.pts, pts);
        dump(&mut out, &f.image, f.duration)?;
        pts += u64::from(f.duration);
    }
    let check = |n: usize, f: heif_avc::SequenceFrame| {
        let g = &frames[n];
        assert_eq!(
            (g.play_index, g.index, g.sample_index, g.pts, g.duration),
            (f.play_index, f.index, f.sample_index, f.pts, f.duration)
        );
        assert_eq!(
            (
                g.image.width,
                g.image.height,
                g.image.format,
                g.image.source_color
            ),
            (
                f.image.width,
                f.image.height,
                f.image.format,
                f.image.source_color
            )
        );
        assert!(g.image.bytes == f.image.bytes);
    };
    for (i, f) in frames.iter().enumerate().rev() {
        check(i, d.seek_frame(i as u64)?);
        if i + 1 < frames.len() {
            check(i + 1, d.next().ok_or("missing successor")??);
        }
        check(i, d.seek_timestamp(f.pts + u64::from(f.duration) - 1)?);
    }
    assert!(d.seek_frame(frames.len() as u64).is_err());
    assert!(d.seek_timestamp(pts).is_err());
    Ok(())
}

fn main() -> Result<()> {
    let a: Vec<_> = env::args().collect();
    match a.get(1).map(String::as_str) {
        Some("encode") => encode(&a),
        Some("reframe") => Ok(fs::write(
            &a[4],
            reframe(&fs::read(&a[2])?, a[3].parse()?, a[5] == "movie")?,
        )?),
        Some("hevc") => hevc(a[2].parse()?),
        Some("join") => Ok(fs::write(
            &a[4],
            join(&fs::read(&a[2])?, &fs::read(&a[3])?)?,
        )?),
        Some("decode") if a[2] == "mixed" => {
            decode_mixed(&a, backend(&a[3]), |d, b| Ok(d.set_avc_backend(b)?))
        }
        Some("inspect") => inspect(&fs::read(&a[3])?, a[2] == "movie", &a[3]),
        Some("decode") => decode(&a),
        _ => {
            for info in heif_avc::available_decoders() {
                println!("{info:?}");
            }
            Ok(())
        }
    }
}

fn reframe(data: &[u8], size: usize, movie: bool) -> Result<Vec<u8>> {
    let item = PrimaryItem::parse(data)?;
    let entry = AvcEntry::parse(item.avc_config.ok_or("avcC")?)?;
    let cfg = entry.config_nals();
    let config = heif_core::avc::configuration(cfg[0], cfg[1], size)?;
    assert_eq!(entry.nal_length_size, 4);
    let mut rest = item.data.as_ref();
    let mut slices = Vec::new();
    while !rest.is_empty() {
        let len = u32::from_be_bytes(rest.get(..4).ok_or("length")?.try_into()?) as usize;
        let nal = rest.get(4..4 + len).ok_or("nal")?;
        if nal[0] & 31 == 5 {
            slices.push(nal);
        }
        rest = &rest[4 + len..];
    }
    let packet = heif_core::avc::pack(&slices, size)?;
    if movie {
        let mut writer = heif_core::SequenceWriter::new(
            item.width.try_into()?,
            item.height.try_into()?,
            1000,
            SequencePlays::Finite(1),
            ENCODE_COLOR,
        )?;
        writer.push_sample(&packet, 100, true)?;
        return Ok(writer.finish(heif_core::SequenceConfig::Avc(&config), None)?);
    }
    Ok(heif_core::SingleImage::Avc {
        config: &config,
        packet: &packet,
    }
    .mux_avc(item.width, item.height, ENCODE_COLOR)?)
}
