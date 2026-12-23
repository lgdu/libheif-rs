// SPDX-License-Identifier: LGPL-3.0-or-later
//! Paired with reference.cc. All files live in a temporary case directory.
use std::{env, fs};

const W: u32 = 239;
const H: u32 = 117;
const TILE: (u32, u32) = (96, 64);

macro_rules! codec {
    ($codec:ident, $args:ident) => {{
        use $codec::{
            self as codec, AlphaPrecision, EncodeMode, GridDecoder, GridEncodeOptions, GridEncoder,
            WideFormat,
        };
        let args = &$args;
        if args[1] == "write" {
            let (alpha, prem) = match args[3].as_str() {
                "rgb" => (false, false),
                "straight" => (true, false),
                "prem" => (true, true),
                _ => panic!("invalid alpha mode"),
            };
            let workers = if args[5] == "parallel" { 4 } else { 1 };
            let opts = GridEncodeOptions {
                tile_size: TILE,
                color: match args[4].as_str() {
                    "lossless" => EncodeMode::Lossless,
                    "q80" => EncodeMode::Lossy(80),
                    _ => panic!("invalid mode"),
                },
                alpha: EncodeMode::Lossless,
                threads: workers,
                tile_workers: workers,
            };
            let bytes = fs::read("pixels").unwrap();
            let file = if args[5] == "incremental" {
                let mut grid = if alpha {
                    GridEncoder::new_rgba(W, H, prem, opts)
                } else {
                    GridEncoder::new(W, H, opts)
                }
                .unwrap();
                assert_eq!((grid.columns(), grid.rows()), (3, 2));
                let channels = if alpha { 4 } else { 3 };
                for k in [5, 1, 3, 2, 4, 0] {
                    let (x, y) = (k % 3, k / 3);
                    let (w, h) = grid.tile_dimensions(x, y).unwrap();
                    let mut tile = Vec::new();
                    for row in 0..h {
                        let i = ((y * TILE.1 + row) * W + x * TILE.0) as usize * channels;
                        tile.extend_from_slice(&bytes[i..i + w as usize * channels]);
                    }
                    grid.add_tile(x, y, &tile).unwrap();
                }
                grid.finish()
            } else if alpha {
                codec::encode_grid_rgba(&bytes, W, H, prem, opts)
            } else {
                codec::encode_grid(&bytes, W, H, opts)
            }
            .unwrap();
            fs::write("grid.heif", file).unwrap();
            return;
        }
        let data = fs::read("grid.heif").unwrap();
        if args[1] == "probe" {
            let index = heif_core::ImageIndex::parse(&data).unwrap();
            println!(
                "{}",
                &index.item(index.primary_id()).unwrap().kind == b"grid"
            );
            return;
        }
        let transform = args[3] == "1";
        let wide = args[4] != "8";
        let policy = AlphaPrecision::Libheif;
        let decoder = GridDecoder::new(&data, transform).unwrap();
        let t = decoder.tiling();
        let alpha = decoder.has_alpha();
        let prem = decoder.is_premultiplied();
        println!(
            "{} {} {} {} {} {} {} {} {} {}",
            t.columns,
            t.rows,
            t.tile_width,
            t.tile_height,
            t.image_width,
            t.image_height,
            t.left_offset,
            t.top_offset,
            u8::from(alpha),
            u8::from(prem)
        );
        for y in 0..t.rows {
            for x in 0..t.columns {
                println!("{}", decoder.tile_id(x, y).unwrap());
            }
        }
        // Read backwards so a sequential decoder cannot pass by accident.
        let channels = (if alpha { 4 } else { 3 }) * if wide { 2 } else { 1 };
        let format = if alpha {
            WideFormat::RgbaLe
        } else {
            WideFormat::RgbLe
        };
        let mut canvas = vec![0; t.image_width as usize * t.image_height as usize * channels];
        let mut count = vec![0u8; canvas.len() / channels];
        for k in (0..t.rows * t.columns).rev() {
            let (x, y) = (k % t.columns, k / t.columns);
            let (left, top, w, h) = t.visible_rect(x, y).unwrap();
            let (cx, cy, cw, ch) = t.visible_crop(x, y).unwrap();
            assert_eq!((w, h), (cw, ch));
            let (raw, crop) = if wide {
                let (raw, rp) = decoder.decode_tile_wide(x, y, format, policy).unwrap();
                let (crop, cp) = decoder
                    .decode_visible_tile_wide(x, y, format, policy)
                    .unwrap();
                assert_eq!((rp, cp), (prem, prem));
                assert_eq!((raw.width, raw.height), (t.tile_width, t.tile_height));
                assert_eq!((crop.width, crop.height), (w, h));
                (raw.bytes, crop.bytes)
            } else if alpha {
                let raw = decoder.decode_tile_rgba(x, y).unwrap();
                let crop = decoder.decode_visible_tile_rgba(x, y).unwrap();
                assert_eq!(raw.premultiplied, prem);
                assert_eq!(crop.premultiplied, prem);
                assert_eq!((raw.width, raw.height), (t.tile_width, t.tile_height));
                assert_eq!((crop.width, crop.height), (w, h));
                (raw.rgba, crop.rgba)
            } else {
                let raw = decoder.decode_tile(x, y).unwrap();
                let crop = decoder.decode_visible_tile(x, y).unwrap();
                assert_eq!((raw.width, raw.height), (t.tile_width, t.tile_height));
                assert_eq!((crop.width, crop.height), (w, h));
                (raw.rgb, crop.rgb)
            };
            fs::write(format!("{x}-{y}.rust"), &raw).unwrap();
            for row in 0..h {
                let i = ((top + row) * t.image_width + left) as usize;
                let j = ((cy + row) * t.tile_width + cx) as usize;
                let width = w as usize;
                for v in &mut count[i..i + width] {
                    *v += 1;
                }
                let src =
                    &crop[row as usize * width * channels..(row + 1) as usize * width * channels];
                assert!(src == &raw[j * channels..(j + width) * channels]);
                canvas[i * channels..(i + width) * channels].copy_from_slice(src);
            }
        }
        assert!(
            count.iter().all(|&v| v == 1),
            "overlap or hole in visible rectangles"
        );
        if transform {
            let full = if wide && alpha {
                codec::decode_wide_rgba_with_precision(&data, format, policy)
                    .unwrap()
                    .0
                    .bytes
            } else if wide {
                codec::decode_wide(&data, format).unwrap().bytes
            } else if alpha {
                codec::decode_rgba_with_threads(&data, 4).unwrap().rgba
            } else {
                codec::decode_with_threads(&data, 4).unwrap().rgb
            };
            assert!(full == canvas, "stitched and whole-grid pixels differ");
        }
        if !alpha && !wide {
            fs::write(
                "compat.rust",
                decoder.decode_rgb_like_libheif().unwrap().rgb,
            )
            .unwrap();
        }
        fs::write("full.rust", canvas).unwrap();
    }};
}

fn main() {
    let args: Vec<_> = env::args().collect();
    match args[2].as_str() {
        "avif" => codec!(heif_avif, args),
        "heic" => codec!(heif_heic, args),
        _ => panic!("invalid codec"),
    }
}
