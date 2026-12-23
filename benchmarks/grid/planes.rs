// SPDX-License-Identifier: LGPL-3.0-or-later
//! Shared native-plane fixtures and checks for the Grid and derived readers.
use heif_avif::{Format, PlanarImage};
use heif_core::Nclx;
use std::fs;

pub fn input(args: &[String]) -> PlanarImage {
    use Format::*;
    let formats = [
        [I400, I400p10, I400p12],
        [I420, I420p10, I420p12],
        [I422, I422p10, I422p12],
        [I444, I444p10, I444p12],
    ];
    let chroma: usize = args[3].parse().unwrap();
    let depth: usize = args[4].parse().unwrap();
    let transfer = args[5].parse().unwrap();
    let hdr = transfer != 13;
    PlanarImage {
        width: args[6].parse().unwrap(),
        height: args[7].parse().unwrap(),
        format: formats[chroma][(depth - 8) / 2],
        source_color: Nclx {
            primaries: if hdr { 9 } else { 1 },
            transfer,
            matrix: if hdr { 9 } else { 6 },
            full_range: !hdr,
        },
        bytes: fs::read("source").unwrap(),
    }
}

pub fn dump(name: &str, image: &PlanarImage, alpha: &[u8]) {
    println!(
        "{} {} {} {}",
        image.width,
        image.height,
        image.format.chroma_id(),
        image.format.bit_depth()
    );
    use std::io::Write;
    let mut file = fs::File::create(format!("{name}.rust")).unwrap();
    file.write_all(&image.bytes).unwrap();
    file.write_all(alpha).unwrap();
}

// GridTiling is a distinct type for each codec.
macro_rules! tiles {
    ($tiling:expr, $full:expr, $tile_at:expr, $tile_id:expr, $prefix:expr) => {{
        let (t, full, tile_at, tile_id, prefix) = ($tiling, &$full, $tile_at, $tile_id, $prefix);
        assert_eq!(t.visible_size(), (full.width, full.height));
        println!(
            "{} {} {} {} {} {} {} {}",
            t.columns,
            t.rows,
            t.tile_width,
            t.tile_height,
            t.image_width,
            t.image_height,
            t.left_offset,
            t.top_offset
        );
        let mut crops = String::new();
        let mut covered = vec![false; (full.width * full.height) as usize];
        for y in 0..t.rows {
            for x in 0..t.columns {
                let (tile, mask) = tile_at(x, y, false);
                assert_eq!((tile.width, tile.height), (t.tile_width, t.tile_height));
                print!("{} ", tile_id(x, y));
                $crate::planes::dump(&format!("{prefix}{x}-{y}"), &tile, &mask);
                let (visible, mask) = tile_at(x, y, true);
                let (left, top, w, h) = t.visible_rect(x, y).unwrap();
                let (l, top_in_tile, cw, ch) = t.visible_crop(x, y).unwrap();
                assert_eq!((w, h), (cw, ch));
                assert_eq!((w, h), (visible.width, visible.height));
                let r = tile.width - l - w;
                let b = tile.height - top_in_tile - h;
                crops.push_str(&format!("{l} {r} {top_in_tile} {b}\n"));
                $crate::planes::dump(&format!("{prefix}{x}-{y}-visible"), &visible, &mask);
                // Independently check placement with luma, which is unaffected
                // by full-range chroma resampling even at a tile boundary.
                for row in 0..h {
                    let start = ((row + top) * full.width + left) as usize;
                    let end = start + w as usize;
                    for pixel in &mut covered[start..end] {
                        assert!(!*pixel);
                        *pixel = true;
                    }
                    if full.source_color.full_range {
                        let unit = full.format.bytes_per_sample();
                        let offset = (row * w) as usize * unit;
                        assert!(
                            visible.bytes[offset..offset + w as usize * unit]
                                == full.bytes[start * unit..end * unit],
                            "luma placement"
                        );
                    }
                }
            }
        }
        assert!(covered.iter().all(|v| *v));
        std::fs::write(format!("{prefix}crops"), crops).unwrap();
    }};
}
pub(crate) use tiles;
