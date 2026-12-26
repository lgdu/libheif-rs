// SPDX-License-Identifier: LGPL-3.0-or-later
mod uncompressed_pixels;
use heif_core::{
    SequenceConfig, SequenceDescriptions, SequencePlays, SequenceWriter, UncompressedTrack,
    uncompressed::{Component, Image, Interleave, Layout, SampleFormat, Sampling, SequenceEncoder},
};
use heif_sequence::SequenceDecoder;
use std::{
    fs,
    io::{self, Write},
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn filled(layout: &Layout, width: u32, height: u32, index: u32) -> Result<Image> {
    let mut img = layout.blank(width, height)?;
    for (i, plane) in img.planes.iter_mut().enumerate() {
        let c = &layout.components[i];
        let (w, _) = layout.dimensions(i, width, height)?;
        for (p, s) in plane.chunks_exact_mut(c.bytes()).enumerate() {
            let x = p as u32 % w;
            let y = p as u32 / w;
            let value = x + 17 * y + i as u32 * 31 + index * 53;
            for (n, b) in s.iter_mut().enumerate() {
                *b = (value + n as u32 * 67) as u8;
            }
            if c.depth % 8 != 0 {
                *s.last_mut().unwrap() &= (1 << (c.depth % 8)) - 1;
            }
        }
    }
    Ok(img)
}
fn dump(img: &Image, dt: u32, out: &mut impl Write) -> Result<()> {
    for v in [img.width, img.height, dt, img.planes.len() as u32] {
        out.write_all(&v.to_le_bytes())?
    }
    for (i, (c, p)) in img.layout.components.iter().zip(&img.planes).enumerate() {
        let (w, h) = img.layout.dimensions(i, img.width, img.height)?;
        for n in [c.kind as u32, c.depth as u32, c.format as u32, w, h] {
            out.write_all(&n.to_le_bytes())?
        }
        out.write_all(p)?;
    }
    Ok(())
}
fn generate() -> Result<()> {
    for (name, mut l) in [
        ("rgb", Layout::rgb(8, false)),
        ("rgba", Layout::rgb(8, true)),
        ("mono", Layout::mono(8)),
        ("tiled", Layout::rgb(8, false)),
        ("row", Layout::rgb(8, false)),
        ("component", Layout::rgb(8, false)),
        ("tile-component", Layout::rgb(8, false)),
        ("rgb16", Layout::rgb(16, false)),
        ("yuv420", Layout::yuv(8, Sampling::Yuv420)),
        ("yuv422", Layout::yuv(8, Sampling::Yuv422)),
        ("nv12", Layout::yuv(8, Sampling::Yuv420)),
        ("yuv444", Layout::yuv(8, Sampling::Full)),
    ] {
        match name {
            "tiled" => {
                l.columns = 2;
                l.rows = 3;
            }
            "component" => l.interleave = Interleave::Component,
            "tile-component" => {
                l.interleave = Interleave::TileComponent;
                l.columns = 2;
                l.rows = 3;
            }
            "row" => l.interleave = Interleave::Row,
            "nv12" => l.interleave = Interleave::Mixed,
            "rgb16" => {
                l.interleave = Interleave::Component;
                l.little_endian = true;
            }
            _ => {}
        }
        let img = filled(&l, 16, 12, 0)?;
        let file = img.encode_with_short_form(false)?;
        assert_eq!(Image::decode(&file)?, img);
        if matches!(name, "rgb" | "rgba") {
            let short = img.encode()?;
            assert!(short.len() < file.len());
            assert_eq!(Image::decode(&short)?, img);
            fs::write(format!("still-short-{name}"), short)?;
        }
        fs::write(format!("still-{name}"), file)?;
        let mut writer =
            SequenceEncoder::new(16, 12, 1000, SequencePlays::Finite(2), l.clone(), None)?;
        for (i, dt) in [100, 250, 400].into_iter().enumerate() {
            writer.push_frame(&filled(&l, 16, 12, i as u32)?, dt)?;
        }
        fs::write(format!("movie-{name}"), writer.finish()?)?;
    }
    for (label, format, bits) in [
        ("uint8", SampleFormat::Unsigned, 8),
        ("uint12", SampleFormat::Unsigned, 12),
        ("uint16", SampleFormat::Unsigned, 16),
        ("uint32", SampleFormat::Unsigned, 32),
        ("int8", SampleFormat::Signed, 8),
        ("int16", SampleFormat::Signed, 16),
        ("int32", SampleFormat::Signed, 32),
        ("float32", SampleFormat::Float, 32),
        ("float64", SampleFormat::Float, 64),
        ("complex32", SampleFormat::Complex, 64),
        ("complex64", SampleFormat::Complex, 128),
    ] {
        let mut c = Component::unsigned(0, bits);
        c.format = format;
        let mut l = Layout::new(vec![c; 4], Interleave::Component);
        l.little_endian = bits % 8 == 0;
        let img = filled(&l, 8, 8, 0)?;
        fs::write(format!("multi-{label}"), img.encode()?)?;
    }
    use heif_core::uncompressed::{Compression, Units};
    for (name, algorithm) in [
        ("deflate", Compression::Deflate),
        ("zlib", Compression::Zlib),
        ("brotli", Compression::Brotli),
    ] {
        for (label, unit) in [
            ("image", Units::Image),
            ("tiles", Units::Tile),
            ("rows", Units::Row),
            ("tiled-rows", Units::Row),
        ] {
            let mut l = Layout::rgb(8, false);
            if unit == Units::Tile || label == "tiled-rows" {
                l.columns = 2;
                l.rows = 3
            }
            let img = filled(&l, 16, 12, 0)?;
            let file = img.encode_compressed(algorithm, unit)?;
            assert_eq!(img, Image::decode(&file)?);
            fs::write(format!("compressed-{name}-{label}"), file)?;
        }
    }
    let a = Layout::rgb(8, false);
    let mut b = Layout::rgb(8, false);
    b.interleave = Interleave::Component;
    b.columns = 3;
    b.rows = 2;
    let mut writer =
        SequenceWriter::with_optional_color(24, 12, 1000, SequencePlays::Finite(2), None)?;
    for (n, (l, w)) in [(&a, 16), (&b, 24), (&a, 16)].into_iter().enumerate() {
        writer.push_sample(
            &filled(l, w, 12, n as u32)?.encode_packet()?,
            [100, 250, 400][n],
            true,
        )?;
    }
    let bytes = writer.finish_with_descriptions(
        SequenceDescriptions {
            configs: &[
                SequenceConfig::UncompressedSized(&a, 16, 12),
                SequenceConfig::UncompressedSized(&b, 24, 12),
            ],
            indices: &[1, 2, 1],
        },
        None,
        None,
    )?;
    fs::write("movie-switch", bytes)?;
    Ok(())
}
fn check_tiles(
    img: &Image,
    mut decode: impl FnMut(u32, u32) -> std::result::Result<Image, heif_core::ItemError>,
) -> Result<()> {
    let l = &img.layout;
    for row in 0..l.rows {
        for col in 0..l.columns {
            let tile = decode(col, row)?;
            assert_eq!(
                (tile.width, tile.height),
                (img.width / l.columns, img.height / l.rows)
            );
            assert_eq!(tile.layout.components, l.components);
            assert_eq!(tile.layout.sampling, l.sampling);
            for (i, c) in l.components.iter().enumerate() {
                let (w, h) = l.dimensions(i, tile.width, tile.height)?;
                let row_bytes = w as usize * c.bytes();
                for y in 0..h {
                    let src = ((row * h + y) * l.columns + col) as usize * row_bytes;
                    let dst = y as usize * row_bytes;
                    assert_eq!(
                        img.planes[i][src..src + row_bytes],
                        tile.planes[i][dst..dst + row_bytes]
                    );
                }
            }
        }
    }
    Ok(())
}
fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().collect();
    if args[1] == "generate" {
        return generate();
    }
    let data = fs::read(&args[2])?;
    let mut out = io::stdout().lock();
    if args[1] == "still" {
        let img = Image::decode(&data)?;
        let item = heif_core::PrimaryItem::parse(&data)?;
        if args[2].contains("bayer_") {
            let grid = img.layout.pattern.as_ref().ok_or("missing Bayer pattern")?;
            assert_eq!((grid.width, grid.height), (2, 2));
            assert!(
                grid.sites
                    .iter()
                    .map(|s| (s.kind, s.gain_bits))
                    .eq([4, 5, 5, 6].map(|k| (k, 1.0f32.to_bits())))
            );
        }
        let name = std::path::Path::new(&args[2])
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or("invalid name")?;
        uncompressed_pixels::verify(name, &data, &img)?;
        if name.starts_with("encode_") {
            uncompressed_pixels::encode(name)?;
        }
        let grid = item.uncompressed_tiling()?;
        assert!(grid.0 > 0 && grid.1 > 0);
        if grid == (img.layout.columns, img.layout.rows) {
            check_tiles(&img, |col, row| item.decode_uncompressed_tile(col, row))?;
        } else {
            assert_eq!(grid, (1, 1));
            assert_eq!(img, item.decode_uncompressed_tile(0, 0)?);
        }
        let bytes = img.encode()?;
        assert_eq!(img, Image::decode(&bytes)?);
        fs::write("repacked", bytes)?;
        return dump(&img, 0, &mut out);
    }
    let track = UncompressedTrack::parse(&data)?;
    let plays = match track.plays {
        SequencePlays::Finite(n) if n <= 2 => n,
        _ => return Err("unexpected repeats".into()),
    };
    let mut frames = Vec::new();
    for pass in 0..plays {
        for index in 0..track.pass_frame_count(pass) {
            let f = track
                .pass_frame_timing(pass, index)
                .ok_or("missing frame")?;
            let img = track.decode_frame(pass, index)?;
            if img.layout.columns * img.layout.rows > 1 {
                check_tiles(&img, |col, row| {
                    img.layout.decode_tile(
                        img.width,
                        img.height,
                        track.samples()[f.sample_index].bytes,
                        col,
                        row,
                    )
                })?;
            }
            dump(&img, f.duration, &mut out)?;
            frames.push((pass, index, f, img));
        }
    }
    // Native component reads cover arbitrary precisions, including RGBA.
    // Verify the generic player only for its supported planar formats.
    let mut seeks = 0;
    if frames.iter().all(|r| {
        matches!(r.3.planes.len(), 1 | 3) && r.3.layout.components.iter().all(|c| c.depth == 8)
    }) {
        let mut d = SequenceDecoder::with_track(&data, 0, 1, 2)?;
        let mut seq = vec![];
        for (pass, index, f, img) in &frames {
            let g = d.next().ok_or("early EOF")??;
            assert_eq!(
                (g.play_index as u64, g.index, g.sample_index, g.duration),
                (*pass, *index, f.sample_index, f.duration)
            );
            let source = if img.layout.components[0].kind == 4 {
                [&img.planes[1][..], &img.planes[2][..], &img.planes[0][..]].concat()
            } else {
                img.planes.concat()
            };
            assert_eq!(g.image.bytes, source);
            seq.push(g);
        }
        assert!(d.next().is_none());
        for (n, f) in seq.iter().enumerate().rev() {
            for g in [
                d.seek_frame(n as u64)?,
                d.seek_timestamp(f.pts + u64::from(f.duration) - 1)?,
            ] {
                assert_eq!(
                    (f.sample_index, f.pts, f.duration),
                    (g.sample_index, g.pts, g.duration)
                );
                assert_eq!(g.image.bytes, f.image.bytes);
                let (w, h) = (g.image.width, g.image.height);
                let rgba = g.into_rgba8()?.image;
                assert_eq!(rgba.rgba.len(), (w * h * 4) as usize);
                assert!(rgba.rgba.chunks_exact(4).all(|p| p[3] == 255));
                if frames[n].3.layout.components[0].kind == 4 {
                    for (pos, p) in rgba.rgba.chunks_exact(4).enumerate() {
                        for (v, plane) in p[..3].iter().zip(&frames[n].3.planes) {
                            assert_eq!(*v, plane[pos]);
                        }
                    }
                }
                seeks += 1;
            }
        }
    }
    fs::write("seeks", seeks.to_string())?;
    Ok(())
}
