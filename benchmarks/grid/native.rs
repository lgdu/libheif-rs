// SPDX-License-Identifier: LGPL-3.0-or-later
//! Native-plane round trips for native.py, in a temporary directory.
use heif_avif::{Format, PlanarImage};
use std::{env, fs};

mod planes;
mod writer;
use planes::{dump, input};

macro_rules! check_grid {
    ($codec:ident, $args:ident) => {{
        use $codec as codec;
        let args = &$args;
        if args[1] == "writer" {
            let options = codec::GridEncodeOptions {
                tile_size: (96, 96),
                color: codec::EncodeMode::Lossless,
                ..Default::default()
            };
            let color = input(args);
            let (w, h, format) = (color.width, color.height, color.format);
            let bits = args[8].parse().unwrap();
            let premultiplied = args[9] == "1";
            let mask = (bits != 0).then(|| PlanarImage {
                width: w,
                height: h,
                format: match bits {
                    8 => Format::I400,
                    10 => Format::I400p10,
                    12 => Format::I400p12,
                    _ => panic!("alpha depth"),
                },
                source_color: color.source_color,
                bytes: fs::read("mask").unwrap(),
            });
            let mut encoder = if mask.is_some() {
                codec::GridEncoder::new_planar_with_alpha(
                    w,
                    h,
                    format,
                    bits,
                    premultiplied,
                    options,
                )
            } else {
                codec::GridEncoder::new_planar(w, h, format, options)
            }
            .unwrap();
            for (x, y) in [(1, 1), (1, 0), (0, 1), (0, 0)] {
                let (tw, th) = encoder.tile_dimensions(x, y).unwrap();
                let tile =
                    |image: &PlanarImage| image.extract_area(x * 96, y * 96, tw, th).unwrap();
                let color = tile(&color);
                if let Some(mask) = &mask {
                    let image = codec::AlphaImage {
                        color,
                        alpha: tile(mask).bytes,
                        alpha_bit_depth: bits,
                        premultiplied,
                    };
                    encoder.add_planar_tile_with_alpha(x, y, &image).unwrap();
                } else {
                    encoder.add_planar_tile(x, y, &color).unwrap();
                }
            }
            fs::write("incremental.heif", encoder.finish().unwrap()).unwrap();
            writer::variants(|canvas, tiles| {
                encoder.finish_with_transforms(canvas, tiles).unwrap()
            });
            return;
        }
        if args[1] == "write" {
            let options = codec::GridEncodeOptions {
                tile_size: (96, 64),
                color: codec::EncodeMode::Lossless,
                tile_workers: 2,
                threads: 2,
                ..Default::default()
            };
            let color = input(args);
            let file = if args.len() == 10 {
                let image = codec::AlphaImage {
                    color,
                    alpha: fs::read("mask").unwrap(),
                    alpha_bit_depth: args[8].parse().unwrap(),
                    premultiplied: args[9] == "1",
                };
                codec::encode_grid_planar_with_alpha(&image, options).unwrap()
            } else {
                codec::encode_grid_planar(&color, options).unwrap()
            };
            fs::write("grid.heif", file).unwrap();
            return;
        }
        if args[1] == "incremental" {
            let file = fs::read("base.heif").unwrap();
            let decoded = codec::GridDecoder::new(&file, true).unwrap();
            let options = codec::GridEncodeOptions {
                tile_size: (96, 64),
                color: codec::EncodeMode::Lossless,
                ..Default::default()
            };
            let (w, h) = decoded.tiling().visible_size();
            let format = decoded.decode_visible_tile_planar(0, 0).unwrap().format;
            let mut encoder = codec::GridEncoder::new_planar(w, h, format, options).unwrap();
            for i in [3, 1, 2, 0] {
                let (x, y) = (i % 2, i / 2);
                let tile = decoded.decode_visible_tile_planar(x, y).unwrap();
                encoder.add_planar_tile(x, y, &tile).unwrap();
            }
            fs::write("grid.heif", encoder.finish().unwrap()).unwrap();
            return;
        }
        let data = fs::read("grid.heif").unwrap();
        let decoder = codec::GridDecoder::new(&data, true).unwrap();
        let (full, mask) = if decoder.has_alpha() {
            let image = codec::decode_planar_with_alpha(&data).unwrap();
            assert_eq!(image.premultiplied, decoder.is_premultiplied());
            println!(
                "{} {}",
                image.alpha_bit_depth,
                u8::from(image.premultiplied)
            );
            (image.color, image.alpha)
        } else {
            (codec::decode_planar(&data).unwrap(), Vec::new())
        };
        dump("planes", &full, &mask);
        if args[1] == "canvas" {
            let parallel = if decoder.has_alpha() {
                let other = codec::decode_planar_with_alpha_and_threads(&data, 4).unwrap();
                assert!(other.alpha == mask);
                assert_eq!(other.premultiplied, decoder.is_premultiplied());
                other.color
            } else {
                codec::decode_planar_with_threads(&data, 4).unwrap()
            };
            assert_eq!(
                (
                    parallel.width,
                    parallel.height,
                    parallel.format,
                    parallel.source_color
                ),
                (full.width, full.height, full.format, full.source_color)
            );
            assert!(full.bytes == parallel.bytes);
            return;
        }
        let tile_at = |x, y, clip| {
            if decoder.has_alpha() {
                let tile = if clip {
                    decoder.decode_visible_tile_planar_with_alpha(x, y)
                } else {
                    decoder.decode_tile_planar_with_alpha(x, y)
                }
                .unwrap();
                assert_eq!(tile.premultiplied, decoder.is_premultiplied());
                (tile.color, tile.alpha)
            } else {
                let tile = if clip {
                    decoder.decode_visible_tile_planar(x, y)
                } else {
                    decoder.decode_tile_planar(x, y)
                }
                .unwrap();
                (tile, Vec::new())
            }
        };
        planes::tiles!(
            decoder.tiling(),
            full,
            tile_at,
            |x, y| decoder.tile_id(x, y).unwrap(),
            ""
        );
        if decoder.has_alpha() {
            return;
        }
        let rgb = if full.format.bit_depth() == 8 {
            decoder.decode_rgb_like_libheif().unwrap().rgb
        } else {
            fs::write("rgb8.rust", decoder.decode_rgb_like_libheif().unwrap().rgb).unwrap();
            let image = decoder
                .decode_wide_like_libheif(codec::WideFormat::RgbLe)
                .unwrap();
            assert_eq!(image.bit_depth, full.format.bit_depth());
            image.bytes
        };
        fs::write("rgb.rust", rgb).unwrap();
    }};
}

fn main() {
    let args: Vec<_> = env::args().collect();
    if args[1] == "concat" {
        for a in 0..=9 {
            for b in 0..=9 {
                println!("{}", heif_core::GridTransform::concat_orientation(a, b));
            }
        }
        return;
    }
    if args[1] == "orientation" {
        use heif_core::{Grid, GridTransform, Orientation};
        let data = fs::read("grid.heif").unwrap();
        let grid = Grid::parse(&data).unwrap();
        let actual: Vec<_> = grid
            .orientation
            .iter()
            .map(|op| match *op {
                Orientation::Rotate(n) => GridTransform::Rotate(n),
                Orientation::Mirror(n) => GridTransform::Mirror(n),
            })
            .collect();
        let expected = GridTransform::from_exif_orientation(args[3].parse().unwrap()).unwrap();
        assert_eq!(actual, expected);
        return;
    }
    match args[2].as_str() {
        "avif" => check_grid!(heif_avif, args),
        "heic" => check_grid!(heif_heic, args),
        _ => panic!("invalid codec"),
    }
}
