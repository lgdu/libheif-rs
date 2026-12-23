// SPDX-License-Identifier: LGPL-3.0-or-later
//! Isolated collection-index worker. Only fixture generation calls a codec.
use super::codec;
use heif_core::{ImageCollection, ImageIndex, ItemError, mux_images};
use heif_pixels::{ENCODE_COLOR, EncodeMode, Format, PlanarImage};
use std::{
    env, fs,
    hint::black_box,
    io::{self, Write},
    path::Path,
};

#[allow(dead_code)]
#[path = "rust_meter.rs"]
mod meter;

const MAX_IMAGES: usize = 1000;
type Error = Box<dyn std::error::Error>;

fn generate(dir: &Path, extension: &str) -> Result<(), Error> {
    let path = |name: &str| dir.join(format!("{name}.{extension}"));
    let planar = |width, height, format, bytes| {
        codec::encode_planar(
            &PlanarImage {
                width,
                height,
                format,
                source_color: ENCODE_COLOR,
                bytes,
            },
            EncodeMode::Lossless,
        )
    };
    let single = planar(128, 96, Format::I420, vec![128; 128 * 96 * 3 / 2])?;
    let opacity: Vec<u8> = (0..128 * 96).map(|i| i as u8).collect();
    let red: Vec<u8> = opacity.iter().flat_map(|&a| [a, 0, 0]).collect();
    let color = codec::encode_lossless(&red, 128, 96)?;
    let thumb = codec::encode_lossless(&[64; 64 * 64 * 3], 64, 64)?;
    let depth = planar(64, 64, Format::I400p10, [0, 2].repeat(64 * 64))?;
    let alpha = planar(128, 96, Format::I400, opacity)?;

    fs::write(path("single"), &single)?;
    let mut images = ImageCollection::new(&[&single, &color, &thumb, &depth, &alpha], 1)?;
    fs::write(path("mixed"), images.write()?)?;
    images.set_thumbnail(3, 2)?;
    images.set_depth(4, 2)?;
    images.set_alpha(5, 2, true)?;
    fs::write(path("linked"), images.write()?)?;
    fs::write(
        path("many"),
        mux_images(&[single.as_slice(); MAX_IMAGES], 999)?,
    )?;
    Ok(())
}

// The caller owns this fixed-size scratch space across all iterations.
// Rows retain the ID order returned by the public top-level iterator.
struct Output {
    primary: u32,
    count: usize,
    rows: [[u32; 5]; MAX_IMAGES],
}

fn query(data: &[u8], out: &mut Output) -> Result<(), ItemError> {
    let index = ImageIndex::parse(black_box(data))?;
    out.primary = index.primary_id();
    out.count = 0;
    for image in index.top_level_images() {
        out.rows.get_mut(out.count).ok_or(ItemError::Limit)?[0] = image.id;
        out.count += 1;
    }
    for row in &mut out.rows[..out.count] {
        let id = row[0];
        *row = [
            id,
            index.thumbnails(id).count() as u32,
            u32::from(index.alpha_image_id(id)?.is_some()),
            u32::from(index.depth_image_id(id)?.is_some()),
            index.other_auxiliary_images(id)?.len() as u32,
        ];
    }
    drop(index);
    black_box(out);
    Ok(())
}

pub fn run(extension: &str) -> Result<(), Error> {
    let args: Vec<_> = env::args().skip(1).collect();
    let (heap, file, iterations) = match args.as_slice() {
        [mode, dir] if mode == "generate" => return generate(Path::new(dir), extension),
        [mode, file, count] if mode == "time" || mode == "heap" => (
            mode == "heap",
            file,
            count.parse::<std::num::NonZeroUsize>()?.get(),
        ),
        _ => return Err("expected generate DIR or (time|heap) FILE ITERATIONS".into()),
    };
    let data = fs::read(file)?;
    let mut out = Output {
        primary: 0,
        count: 0,
        rows: [[0; 5]; MAX_IMAGES],
    };
    for _ in 0..2 {
        query(&data, &mut out)?;
    }
    let (result, ns) = meter::measure(heap, || {
        for _ in 0..iterations {
            query(&data, &mut out)?;
        }
        Ok::<_, ItemError>(())
    });
    result?;
    let (peak, allocations) = meter::stats_for_capacity(heap, 0)?;
    let mut stdout = io::BufWriter::new(io::stdout().lock());
    write!(
        stdout,
        "{ns} {peak} {allocations} {} {}",
        out.primary, out.count
    )?;
    for [id, thumb, alpha, depth, other] in &out.rows[..out.count] {
        write!(stdout, " {id} {thumb} {alpha} {depth} {other}")?;
    }
    writeln!(stdout)?;
    stdout.flush()?;
    Ok(())
}
