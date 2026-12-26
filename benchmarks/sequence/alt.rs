// SPDX-License-Identifier: LGPL-3.0-or-later
//! Planar file protocol shared with alt_reference.cc. Inputs are synthetic.
use heif_core::{ImageIndex, PrimaryItem, SequenceDecodingOptions, SequencePlays, SequenceSample};
use heif_pixels::{AlphaOptions, ENCODE_COLOR, EncodeMode, Format, PlanarImage, PlanarInfo};
use std::{
    fs,
    io::{self, Read, Write},
};

fn plane(
    raw: &mut impl Read,
    width: u32,
    height: u32,
    c: usize,
    b: usize,
) -> io::Result<PlanarImage> {
    use Format::*;
    let format = [
        [I400, I420, I422, I444],
        [I400p10, I420p10, I422p10, I444p10],
        [I400p12, I420p12, I422p12, I444p12],
    ][(b - 8) / 2][c];
    let mut bytes = vec![0; PlanarInfo::required_bytes(width, height, format).unwrap()];
    raw.read_exact(&mut bytes)?;
    Ok(PlanarImage {
        width,
        height,
        format,
        bytes,
        source_color: ENCODE_COLOR,
    })
}
fn write(
    out: &mut impl Write,
    img: &PlanarImage,
    duration: u32,
    alpha: Option<(u8, &[u8])>,
) -> io::Result<()> {
    let (b, mask) = alpha.unwrap_or((0, &[]));
    for value in [
        img.width,
        img.height,
        img.format.chroma_id().into(),
        img.format.bit_depth().into(),
        duration,
        b.into(),
    ] {
        out.write_all(&value.to_le_bytes())?;
    }
    out.write_all(&img.bytes)?;
    out.write_all(mask)
}
fn sync(samples: &[SequenceSample<'_>]) -> String {
    samples
        .iter()
        .enumerate()
        .filter(|(_, s)| s.is_sync)
        .map(|(i, _)| i.to_string())
        .collect::<Vec<_>>()
        .join(",")
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let a: Vec<_> = std::env::args().collect();
    use heif_avif::EncoderBackend::{Rav1e, Svt};
    use heif_heic::EncoderBackend::Kvazaar;
    if a.len() == 1 {
        println!(
            "rav1e {} svt {} kvazaar {}",
            Rav1e.version().unwrap(),
            Svt.version().unwrap(),
            Kvazaar.version().unwrap()
        );
        return Ok(());
    }
    let movie = a[2] == "movie";
    let plugin = a[3].as_str();
    macro_rules! run {
        ($lib:ident,$backend:expr,$record:ident) => {{
            use $lib as codec;
            if a[1] == "encode" {
                let (w, h, c, b) = (a[4].parse()?, a[5].parse()?, a[6].parse()?, a[7].parse()?);
                let mode = match a[8].as_str() {
                    "lossless" => EncodeMode::Lossless,
                    // The rav1e descriptor has no registered quality default in 1.23.7.
                    "default" => EncodeMode::Lossy(if plugin == "rav1e" { 0 } else { 50 }),
                    q => EncodeMode::Lossy(q.parse()?),
                };
                let alpha: usize = a[14].parse()?;
                let threads = a[16].parse::<u32>()?.max(1);
                let speed = if a[15] == "-1" {
                    None
                } else {
                    Some(a[15].parse()?)
                };
                let choice = codec::EncoderChoice {
                    backend: $backend,
                    speed,
                };
                let aux = if plugin == "svt" || (movie && plugin == "kvazaar") {
                    codec::EncoderChoice::default()
                } else {
                    choice
                };
                let mut raw = fs::File::open("raw")?;
                let mut read = || -> io::Result<_> {
                    let color = plane(&mut raw, w, h, c, b)?;
                    let mask = (alpha != 0)
                        .then(|| plane(&mut raw, w, h, 0, alpha))
                        .transpose()?;
                    Ok((color, mask))
                };
                let file = if movie {
                    let mut enc = codec::SequenceEncoder::new(codec::SequenceEncodingOptions {
                        color: mode,
                        alpha: mode,
                        threads,
                        plays: SequencePlays::Finite(a[11].parse()?),
                        keyframe_interval: if a[12] == "intra" { 1 } else { a[13].parse()? },
                        ..Default::default()
                    })?;
                    enc.set_backends(choice, aux)?;
                    for d in a[10].split(',') {
                        let (img, mask) = read()?;
                        enc.push_frame(&img, mask.as_ref(), d.parse()?)?;
                    }
                    enc.finish()?
                } else {
                    let (img, mask) = read()?;
                    if let Some(mask) = mask {
                        codec::encode_planar_with_alpha_backends(
                            &img,
                            &mask,
                            AlphaOptions {
                                threads: Some(threads),
                                ..AlphaOptions::new(mode)
                            },
                            choice,
                            aux,
                        )?
                    } else {
                        codec::encode_planar_with_backend(&img, mode, threads, choice)?
                    }
                };
                assert_eq!(raw.read(&mut [0])?, 0);
                fs::write(&a[9], file)?;
            } else {
                let data = fs::read(&a[4])?;
                let mut out = fs::File::create(&a[5])?;
                let mut packet = fs::File::create(format!("{}.packet", a[5]))?;
                if movie {
                    let opts = SequenceDecodingOptions {
                        max_plays: 2,
                        num_codec_threads: 1,
                        ..Default::default()
                    };
                    let decoder = codec::SequenceDecoder::with_libheif_options(&data, opts)?;
                    let track = decoder.track();
                    fs::write(format!("{}.config", a[5]), track.$record)?;
                    assert_eq!(track.timescale, 1000);
                    assert_eq!(track.plays, SequencePlays::Finite(2));
                    for s in track.samples() {
                        packet.write_all(s.bytes)?;
                    }
                    println!(
                        "{} {}",
                        sync(track.samples()),
                        track
                            .alpha_track()
                            .map_or_else(|| "-".into(), |t| sync(t.samples()))
                    );
                    let mut frames = vec![];
                    let mut pts = 0;
                    for f in decoder {
                        let f = f?;
                        assert_eq!(pts, f.pts);
                        pts += u64::from(f.duration);
                        write(
                            &mut out,
                            &f.image,
                            f.duration,
                            f.alpha
                                .as_ref()
                                .map(|p| (p.format.bit_depth(), p.bytes.as_slice())),
                        )?;
                        frames.push(f);
                    }
                    if a[1] == "seek" {
                        let mut cursor = codec::SequenceDecoder::with_libheif_options(&data, opts)?
                            .into_cursor();
                        for (i, f) in frames.iter().enumerate().rev() {
                            for got in [
                                cursor.seek_frame(i as u64)?,
                                cursor.seek_timestamp(f.pts + u64::from(f.duration) - 1)?,
                            ] {
                                assert_eq!(
                                    (got.sample_index, got.pts, got.duration),
                                    (f.sample_index, f.pts, f.duration)
                                );
                                assert_eq!(got.image.bytes, f.image.bytes);
                                assert_eq!(
                                    got.alpha.as_ref().map(|p| &p.bytes),
                                    f.alpha.as_ref().map(|p| &p.bytes)
                                );
                            }
                        }
                    }
                } else {
                    let item = PrimaryItem::parse(&data)?;
                    fs::write(format!("{}.config", a[5]), item.$record.unwrap())?;
                    packet.write_all(&item.data)?;
                    let index = ImageIndex::parse(&data)?;
                    if index.alpha_image_id(index.primary_id())?.is_some() {
                        let img = codec::decode_planar_with_alpha(&data)?;
                        write(
                            &mut out,
                            &img.color,
                            0,
                            Some((img.alpha_bit_depth, &img.alpha)),
                        )?;
                    } else {
                        write(&mut out, &codec::decode_planar(&data)?, 0, None)?;
                    }
                }
            }
        }};
    }
    match plugin {
        "rav1e" | "dav1d" => run!(heif_avif, Rav1e, av1_config),
        "svt" => run!(heif_avif, Svt, av1_config),
        "kvazaar" | "libde265" => run!(heif_heic, Kvazaar, hevc_config),
        _ => return Err("unknown codec".into()),
    }
    Ok(())
}
