// SPDX-License-Identifier: LGPL-3.0-or-later
//! Lossless HT. Keep the actual origin of each component when reducing.
use heif_core::{DecoderBackend, ItemError, PrimaryItem};
use heif_j2k::{self as j2k, DecodeLimits, Format::*, GridComponents, HtOptions, ReferenceGrid};
use heif_pixels::ENCODE_COLOR;
use std::fs;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn dense(file: &[u8], p: &GridComponents, backend: DecoderBackend) -> Result<&'static str> {
    match j2k::decode_planar_with_backend(file, backend) {
        Ok(img) => {
            assert_eq!(
                (img.width, img.height, img.format),
                (p.width, p.height, p.format)
            );
            assert!(img.bytes == p.bytes);
            Ok("exact")
        }
        Err(j2k::Error::UnverifiedReconstruction) => Ok("unverified"),
        Err(j2k::Error::Container(ItemError::Unsupported(
            "use decode_resolution for phased chroma",
        ))) => Ok("phased"),
        Err(j2k::Error::Decode(DecoderBackend::Ffmpeg)) => Ok("decode-error"),
        Err(e) => Err(e.into()),
    }
}

fn main() -> Result<()> {
    for f in [
        I400, I420, I422, I444, I400p10, I420p10, I422p10, I444p10, I400p12, I420p12, I422p12,
        I444p12,
    ] {
        for (w, h, tile, span) in [(137, 111, (3, 3), (80, 64)), (136, 110, (2, 4), (81, 63))] {
            for (x, y) in [(12, 8), (13, 8), (12, 9), (13, 9)] {
                let name = format!("phase-{f:?}-{w}-{x}-{y}");
                let mut p = GridComponents {
                    grid: ReferenceGrid {
                        image: (x, y),
                        tile,
                    },
                    width: w,
                    height: h,
                    format: f,
                    source_color: ENCODE_COLOR,
                    bytes: vec![],
                };
                let n = p.required_bytes()? / f.bytes_per_sample();
                p.bytes = (0..n)
                    .flat_map(|i| {
                        let v =
                            ((i * 1879 + i / 73 * 571 + 97) & ((1 << f.bit_depth()) - 1)) as u16;
                        v.to_le_bytes().into_iter().take(f.bytes_per_sample())
                    })
                    .collect();
                let file = p.encode_ht(HtOptions {
                    lossless: true,
                    decompositions: 3,
                    tile: Some(span),
                    tlm: true,
                    ..Default::default()
                })?;
                let item = PrimaryItem::parse(&file)?;
                let info = j2k::Codestream::parse(&item.data)?;
                assert!(info.high_throughput && info.reversible && info.levels == 3);
                fs::write(format!("{name}.heif"), &file)?;
                fs::write(format!("{name}.j2k"), &item.data)?;
                let opj = dense(&file, &p, DecoderBackend::OpenJpeg)?;
                let ff = dense(&file, &p, DecoderBackend::Ffmpeg)?;
                for drop in 0..=3 {
                    let r = j2k::decode_resolution_layers(&file, drop, 1, DecodeLimits::default())?;
                    assert_eq!(r.format, f);
                    assert_eq!(r.bytes.len(), r.required_bytes()?);
                    let step = 1 << drop;
                    assert_eq!(r.grid.tile, (tile.0.div_ceil(step), tile.1.div_ceil(step)));
                    if drop == 0 {
                        assert!(r.bytes == p.bytes);
                    }
                    let mut shape = Vec::new();
                    for i in 0..f.plane_count() {
                        let c = r.component(i as u32)?;
                        shape.push(format!(
                            "{}+{}:{}x{}.{}",
                            c.origin.0,
                            c.origin.1,
                            c.width,
                            c.height,
                            f.bit_depth()
                        ));
                    }
                    fs::write(format!("{name}-{drop}.bin"), &r.bytes)?;
                    println!(
                        "{name} {f:?} {w} {h} {x} {y} {drop} {} {opj} {ff}",
                        shape.join(",")
                    );
                }
            }
        }
    }
    Ok(())
}
