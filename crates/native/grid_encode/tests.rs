// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;
use crate::{decode, decode_rgba_with_threads, decode_with_threads};
use heif_core::{Grid, ImageIndex};

fn options() -> GridEncodeOptions {
    GridEncodeOptions {
        tile_size: (64, 80),
        color: EncodeMode::Lossless,
        ..Default::default()
    }
}

fn pixels(w: u32, h: u32, rgba: bool, premultiplied: bool) -> Vec<u8> {
    (0..w * h)
        .flat_map(|i| {
            let x = i % w;
            let y = i / w;
            let a = (x * 31 + y * 199) & 255;
            let [r, g, b] = [x * 23, y * 47, x + y].map(|value| {
                let c = value & 255;
                if premultiplied {
                    ((c * a + 127) / 255) as u8
                } else {
                    c as u8
                }
            });
            [r, g, b, a as u8]
                .into_iter()
                .take(if rgba { 4 } else { 3 })
        })
        .collect()
}

#[test]
fn grid_roundtrip_preserves_every_pixel_and_tile_order() {
    let opts = options();
    let parallel = GridEncodeOptions {
        threads: 4,
        tile_workers: 4,
        ..opts
    };
    for (w, h) in [(1, 1), (64, 160), (128, 80), (131, 95)] {
        let src = pixels(w, h, false, false);
        let file = encode_grid(&src, w, h, opts).unwrap();
        let grid = Grid::parse(&file).unwrap();
        assert_eq!((grid.width, grid.height), (w, h));
        assert_eq!((grid.columns, grid.rows), (w.div_ceil(64), h.div_ceil(80)));
        assert!(
            grid.tiles
                .iter()
                .all(|t| (t.width, t.height) == opts.tile_size && !t.has_transform)
        );
        assert!(!grid.has_alpha);
        assert!(decode(&file).unwrap().rgb == src);
        if grid.tiles.len() >= 4 {
            let multi = encode_grid(&src, w, h, parallel).unwrap();
            assert!(file == multi);
            assert!(decode_with_threads(&multi, 4).unwrap().rgb == src);
        }

        for prem in [false, true] {
            let src = pixels(w, h, true, prem);
            let file = encode_grid_rgba(&src, w, h, prem, opts).unwrap();
            let index = ImageIndex::parse(&file).unwrap();
            assert_eq!(index.items().len(), 2 * (1 + grid.tiles.len()));
            assert!(index.grid().unwrap().has_alpha);
            assert!(decode(&file).is_err());
            for threads in [1, 4] {
                let image = decode_rgba_with_threads(&file, threads).unwrap();
                assert_eq!(
                    (image.width, image.height, image.premultiplied),
                    (w, h, prem)
                );
                assert!(image.rgba == src);
            }
            if grid.tiles.len() >= 4 {
                assert!(file == encode_grid_rgba(&src, w, h, prem, parallel).unwrap());
            }
        }
    }
}

#[test]
fn lossy_grid_handles_interior_stride_and_partial_edges() {
    for (w, h) in [(143, 99), (144, 98)] {
        let opts = GridEncodeOptions {
            color: EncodeMode::Lossy(79),
            threads: 4,
            tile_workers: 4,
            ..options()
        };
        let rgb = pixels(w, h, false, false);
        let file = encode_grid(&rgb, w, h, opts).unwrap();
        let expected = if cfg!(heif_av1) && (w | h) & 1 != 0 {
            Format::I444
        } else {
            Format::I420
        };
        assert_eq!(
            crate::grid_format(&Grid::parse(&file).unwrap()).unwrap(),
            expected
        );
        let img = decode(&file).unwrap();
        let rgba = pixels(w, h, true, false);
        let file = encode_grid_rgba(&rgba, w, h, false, opts).unwrap();
        let out = decode_rgba_with_threads(&file, 4).unwrap();
        for ((a, b), src) in out
            .rgba
            .chunks_exact(4)
            .zip(img.rgb.chunks_exact(3))
            .zip(rgba.chunks_exact(4))
        {
            assert_eq!(&a[..3], b);
            assert_eq!(a[3], src[3]);
        }
    }
}

#[test]
fn pad_repeats_last_visible_row_and_column() {
    for alpha in [false, true] {
        let src = pixels(71, 83, alpha, false);
        let step = if alpha { 4 } else { 3 };
        let mut out = vec![0; 100];
        pad_tile(&mut out, &src, (71, 83), (64, 80), (64, 80), alpha).unwrap();
        assert_eq!(out.len(), 64 * 80 * step);
        for (i, pixel) in out.chunks_exact(step).enumerate() {
            let x = 64 + (i % 64).min(6);
            let y = 80 + (i / 64).min(2);
            let start = step * (y * 71 + x);
            assert_eq!(pixel, &src[start..start + step]);
        }
    }
}

#[test]
fn validates_raster_and_limits_before_starting_any_worker() {
    let opts = options();
    for bad in [
        GridEncodeOptions {
            tile_size: (63, 64),
            ..opts
        },
        GridEncodeOptions {
            tile_size: (64, 79),
            ..opts
        },
        GridEncodeOptions {
            tile_size: (0, 64),
            ..opts
        },
        GridEncodeOptions {
            tile_size: (65536, 64),
            ..opts
        },
        GridEncodeOptions {
            color: EncodeMode::Lossy(101),
            ..opts
        },
        GridEncodeOptions { threads: 0, ..opts },
        GridEncodeOptions {
            threads: 65,
            ..opts
        },
        GridEncodeOptions {
            tile_workers: 0,
            ..opts
        },
        GridEncodeOptions {
            tile_workers: 2,
            ..opts
        },
        GridEncodeOptions {
            tile_workers: 5,
            threads: 5,
            ..opts
        },
    ] {
        assert!(encode_grid(&[0; 3], 1, 1, bad).is_err());
        assert!(encode_grid_rgba(&[0; 4], 1, 1, false, bad).is_err());
    }
    assert!(
        encode_grid_rgba(
            &[0; 4],
            1,
            1,
            true,
            GridEncodeOptions {
                alpha: EncodeMode::Lossy(110),
                ..opts
            }
        )
        .is_err()
    );
    assert!(encode_grid(&[0; 4], 1, 1, opts).is_err());
    assert!(encode_grid_rgba(&[0; 3], 1, 1, true, opts).is_err());
    assert_eq!(layout(u32::MAX, 20, opts, false), Err(Limit));
    assert_eq!(layout(64 * 257, 1, opts, false), Err(Limit));
    assert_eq!(layout(64, 80 * 257, opts, true), Err(Limit));
    assert_eq!(layout(64 * 250, 80 * 4, opts, false), Err(Limit));
    assert_eq!(layout(64 * 250, 80 * 2, opts, true), Err(Limit));
    assert_eq!(layout(64 * 111, 80 * 9, opts, false), Ok((111, 9)));
}

fn plane_fixture(w: u32, h: u32, format: Format) -> crate::PlanarImage {
    let unit = format.bytes_per_sample();
    let samples = crate::PlanarInfo::required_bytes(w, h, format).unwrap() / unit;
    let mask = (1 << format.bit_depth()) - 1;
    let bytes = (0..samples)
        .flat_map(|i| {
            ((i * 103 + 37) as u16 & mask)
                .to_le_bytes()
                .into_iter()
                .take(unit)
        })
        .collect();
    crate::PlanarImage {
        width: w,
        height: h,
        source_color: heif_pixels::ENCODE_COLOR,
        bytes,
        format,
    }
}

/// Emit the original, unmodified AVIF files for the three-reader comparison.
#[cfg(heif_av1)]
#[test]
#[ignore = "run with benchmarks/c-api/p202_grid.py"]
fn p202_strict_transparent_tail_tiles() {
    use crate::{AlphaImage, decode_planar_with_alpha_and_threads};
    let dir = std::path::PathBuf::from(std::env::var_os("HEIF_P20_GRID_OUTPUT").unwrap());
    for (sampling, formats, sizes) in [
        (
            420,
            [Format::I420, Format::I420p10, Format::I420p12],
            [(66, 66), (126, 122)],
        ),
        (
            422,
            [Format::I422, Format::I422p10, Format::I422p12],
            [(66, 65), (126, 121)],
        ),
        (
            444,
            [Format::I444, Format::I444p10, Format::I444p12],
            [(65, 65), (125, 121)],
        ),
    ] {
        for format in formats {
            let bits = format.bit_depth();
            for (w, h) in sizes {
                for premultiplied in [false, true] {
                    let alpha = (0..w * h)
                        .flat_map(|i| {
                            (((i * 317 + 71) & ((1 << bits) - 1)) as u16)
                                .to_le_bytes()
                                .into_iter()
                                .take(format.bytes_per_sample())
                        })
                        .collect();
                    let image = AlphaImage {
                        color: plane_fixture(w, h, format),
                        alpha,
                        alpha_bit_depth: bits,
                        premultiplied,
                    };
                    let file = encode_grid_planar_with_alpha(
                        &image,
                        GridEncodeOptions {
                            tile_size: (64, 64),
                            threads: 2,
                            tile_workers: 2,
                            ..options()
                        },
                    )
                    .unwrap();
                    let prem = u8::from(premultiplied);
                    let name = format!("grid-{sampling}-{bits}-{w}x{h}-{prem}.avif");
                    std::fs::write(dir.join(&name), &file).unwrap();
                    let got = decode_planar_with_alpha_and_threads(&file, 2).unwrap();
                    assert_eq!(got.color.format, format);
                    assert_eq!(got.alpha_bit_depth, bits);
                    assert_eq!(got.premultiplied, premultiplied);
                    assert!(got.color.bytes == image.color.bytes, "{name}: color");
                    assert!(got.alpha == image.alpha, "{name}: alpha");
                }
            }
        }
    }
}

fn hdr_color(transfer: u16) -> heif_core::Nclx {
    heif_core::Nclx {
        primaries: 9,
        transfer,
        matrix: 9,
        full_range: false,
    }
}

#[test]
fn planar_tiles_preserve_native_samples_and_repeat_each_plane_edge() {
    use Format::*;
    for format in [
        I400, I400p10, I400p12, I420, I420p10, I420p12, I422, I422p10, I422p12, I444, I444p10,
        I444p12,
    ] {
        let w = if cfg!(heif_av1) && format.chroma_divisor() == 2 {
            68
        } else {
            67
        };
        let h = if cfg!(heif_av1) && format.chroma_divisor_y() == 2 {
            84
        } else {
            83
        };
        let image = plane_fixture(w, h, format);
        let opts = GridEncodeOptions {
            threads: 4,
            tile_workers: 4,
            ..options()
        };
        let file = encode_grid_planar(&image, opts).unwrap();
        let grid = Grid::parse(&file).unwrap();
        assert_eq!(grid.color, Some(image.source_color));
        assert_eq!(crate::grid_format(&grid).unwrap(), format);
        assert_eq!(
            (grid.width, grid.height, grid.columns, grid.rows),
            (w, h, 2, 2)
        );

        let decoded = crate::decode_planar_with_threads(&file, 4).unwrap();
        assert!(decoded.bytes == image.bytes);
        assert_eq!(
            (decoded.width, decoded.height, decoded.format),
            (w, h, format)
        );
        // Check every coded sample, including padding hidden by the canvas.
        let unit = format.bytes_per_sample();
        for (i, tile) in grid.tiles.iter().enumerate() {
            crate::with_tile(tile, 1, None, |picture| {
                let view = picture.view();
                assert_eq!(view.format(), format);
                let mut offset = 0;
                for plane in 0..format.plane_count() {
                    let (tw, th) = view.dimensions(plane).unwrap();
                    let width = (w as usize).div_ceil(64 / tw);
                    let height = (h as usize).div_ceil(80 / th);
                    for y in 0..th {
                        let row = view.row(plane, y).unwrap();
                        let sy = ((i / 2) * th + y).min(height - 1);
                        for x in 0..tw {
                            let sx = ((i % 2) * tw + x).min(width - 1);
                            let at = offset + (sy * width + sx) * unit;
                            if unit == 1 {
                                assert_eq!(row[x], image.bytes[at]);
                            } else {
                                let value = u16::from_ne_bytes([row[2 * x], row[2 * x + 1]]);
                                assert_eq!(value.to_le_bytes(), image.bytes[at..at + 2]);
                            }
                        }
                    }
                    offset += width * height * unit;
                }
                assert_eq!(offset, image.bytes.len());
            })
            .unwrap();
        }
    }
}

#[test]
fn incremental_planar_locks_profile_and_retries_visible_edges() {
    use crate::GridEncoder;
    let format = Format::I420p10;
    let mut rgb = GridEncoder::new(76, 80, options()).unwrap();
    let mut tile = plane_fixture(64, 80, format);
    assert!(rgb.add_planar_tile(0, 0, &tile).is_err());
    for transfer in [16, 18] {
        let mut writer = GridEncoder::new_planar(76, 80, format, options()).unwrap();
        let mut edge = plane_fixture(12, 80, format);
        assert!(writer.add_tile(0, 0, &[0; 64 * 80 * 3]).is_err());
        assert!(writer.add_planar_tile(0, 0, &edge).is_err());
        assert!(writer.add_planar_tile(2, 0, &edge).is_err());
        edge.bytes[1] |= 0x80;
        assert!(writer.add_planar_tile(1, 0, &edge).is_err());
        assert_eq!(writer.remaining(), 2);
        edge.bytes[1] &= 0x03;
        edge.source_color = hdr_color(transfer);
        writer.add_planar_tile(1, 0, &edge).unwrap();
        assert!(writer.add_planar_tile(1, 0, &edge).is_err());
        assert!(writer.add_planar_tile(0, 0, &tile).is_err());
        assert_eq!(writer.remaining(), 1);
        assert!(writer.finish().is_err());
        tile.source_color = edge.source_color;
        writer.add_planar_tile(0, 0, &tile).unwrap();
        let file = writer.finish().unwrap();
        let grid = Grid::parse(&file).unwrap();
        assert_eq!(grid.color, Some(edge.source_color));
        for tile in grid.tiles {
            assert_eq!(tile.color, Some(edge.source_color));
            crate::with_tile(&tile, 1, None, |picture| {
                assert_eq!(picture.view().source_color(), edge.source_color);
            })
            .unwrap();
        }
    }
}

#[test]
fn planar_grid_rejects_invalid_samples_profile_and_avif_subsampling() {
    let mut image = plane_fixture(67, 81, Format::I422p12);
    if cfg!(heif_av1) {
        assert!(encode_grid_planar(&image, options()).is_err());
        assert!(crate::GridEncoder::new_planar(66, 81, Format::I420, options()).is_err());
    }
    image = plane_fixture(68, 81, Format::I422p12);
    image.source_color = hdr_color(16);
    assert!(encode_grid_planar(&image, options()).is_err());
    image.source_color = heif_pixels::ENCODE_COLOR;
    *image.bytes.last_mut().unwrap() = 16;
    assert!(encode_grid_planar(&image, options()).is_err());
    image.bytes.pop();
    assert!(encode_grid_planar(&image, options()).is_err());
}

#[test]
fn planar_grid_keeps_native_alpha_depth_and_association() {
    use crate::{AlphaImage, decode_planar_with_alpha_and_threads};
    let (w, h) = (70, 84);
    for (color, alpha, premultiplied) in [
        (Format::I422p12, Format::I400, true),
        (Format::I444, Format::I400p10, false),
        (Format::I420p10, Format::I400p12, false),
    ] {
        let mut image = AlphaImage {
            color: plane_fixture(w, h, color),
            alpha: plane_fixture(w, h, alpha).bytes,
            alpha_bit_depth: alpha.bit_depth(),
            premultiplied,
        };
        if color == Format::I420p10 {
            image.color.source_color = hdr_color(16);
        }
        let opts = GridEncodeOptions {
            threads: 2,
            tile_workers: 2,
            ..options()
        };
        let file = encode_grid_planar_with_alpha(&image, opts).unwrap();
        let got = decode_planar_with_alpha_and_threads(&file, 2).unwrap();
        assert_eq!(got.color.format, color);
        assert_eq!(got.color.source_color, image.color.source_color);
        assert_eq!((got.color.width, got.color.height), (w, h));
        assert_eq!(got.premultiplied, premultiplied);
        assert_eq!(got.alpha_bit_depth, alpha.bit_depth());
        assert!(image.color.bytes == got.color.bytes);
        assert!(image.alpha == got.alpha);
        let decoder = crate::GridDecoder::new(&file, true).unwrap();
        let raw = decoder.decode_tile_planar_with_alpha(1, 1).unwrap();
        let edge = decoder.decode_visible_tile_planar_with_alpha(1, 1).unwrap();
        assert_eq!((edge.color.width, edge.color.height), (6, 4));
        assert_eq!((raw.color.width, raw.color.height), opts.tile_size);
        for tile in [&edge, &raw] {
            assert_eq!(tile.premultiplied, premultiplied);
            assert_eq!(tile.alpha_bit_depth, image.alpha_bit_depth);
            let unit = alpha.bytes_per_sample();
            for (i, sample) in tile.alpha.chunks_exact(unit).enumerate() {
                let pitch = tile.color.width as usize;
                let x = 64 + (i % pitch).min(5);
                let y = 80 + (i / pitch).min(3);
                let at = (y * w as usize + x) * unit;
                assert_eq!(sample, &image.alpha[at..at + unit]);
            }
        }
        // Rebuild in reverse order using both pre-padded and visible-only
        // edge tiles. Keep the same per-codec thread budget as the writer.
        let mut writer = crate::GridEncoder::new_planar_with_alpha(
            w,
            h,
            color,
            alpha.bit_depth(),
            premultiplied,
            options(),
        )
        .unwrap();
        for (x, y) in [(1, 1), (0, 1), (1, 0), (0, 0)] {
            let tile = if (x, y) == (0, 1) {
                decoder.decode_tile_planar_with_alpha(x, y).unwrap()
            } else {
                decoder.decode_visible_tile_planar_with_alpha(x, y).unwrap()
            };
            writer.add_planar_tile_with_alpha(x, y, &tile).unwrap();
        }
        assert_eq!(writer.remaining(), 0);
        assert!(writer.finish().unwrap() == file);
        image.alpha.pop();
        assert!(encode_grid_planar_with_alpha(&image, opts).is_err());
    }
}

#[test]
fn incremental_planar_alpha_rejects_invalid_pairs_without_consuming_a_slot() {
    use crate::{AlphaImage, GridEncoder};
    let format = Format::I420p10;
    let create = GridEncoder::new_planar_with_alpha;
    for depth in [0, 7, 9, 11, 16] {
        assert!(create(64, 80, format, depth, false, options()).is_err());
    }
    let bad_quality = GridEncodeOptions {
        alpha: EncodeMode::Lossy(101),
        ..options()
    };
    assert!(create(64, 80, format, 10, false, bad_quality).is_err());
    assert!(matches!(
        create(64 * 250, 160, format, 10, false, options()),
        Err(Limit)
    ));
    if cfg!(heif_av1) {
        assert!(create(65, 80, format, 10, false, options()).is_err());
    }

    let mut writer = create(128, 80, format, 12, true, options()).unwrap();
    let mut tile = AlphaImage {
        color: plane_fixture(64, 80, format),
        alpha: plane_fixture(64, 80, Format::I400p12).bytes,
        alpha_bit_depth: 12,
        premultiplied: true,
    };
    let mut opaque = GridEncoder::new_planar(128, 80, format, options()).unwrap();
    assert!(opaque.add_planar_tile_with_alpha(0, 0, &tile).is_err());
    assert!(writer.add_planar_tile(0, 0, &tile.color).is_err());
    assert!(writer.add_tile(0, 0, &[0; 64 * 80 * 4]).is_err());
    assert!(writer.add_planar_tile_with_alpha(0, 1, &tile).is_err());
    tile.premultiplied = false;
    assert!(writer.add_planar_tile_with_alpha(0, 0, &tile).is_err());
    tile.premultiplied = true;
    tile.alpha_bit_depth = 10;
    tile.alpha.fill(0);
    assert!(writer.add_planar_tile_with_alpha(0, 0, &tile).is_err());
    tile.alpha_bit_depth = 12;
    tile.alpha.pop();
    assert!(writer.add_planar_tile_with_alpha(0, 0, &tile).is_err());
    tile.alpha.push(16);
    assert!(writer.add_planar_tile_with_alpha(0, 0, &tile).is_err());
    assert_eq!(writer.remaining(), 2);

    // No failed attempt may lock in the original profile.
    *tile.alpha.last_mut().unwrap() = 15;
    tile.color.source_color = hdr_color(18);
    writer.add_planar_tile_with_alpha(1, 0, &tile).unwrap();
    assert!(writer.add_planar_tile_with_alpha(1, 0, &tile).is_err());
    tile.color.source_color = hdr_color(16);
    assert!(writer.add_planar_tile_with_alpha(0, 0, &tile).is_err());
    assert_eq!(writer.remaining(), 1);
    assert!(writer.finish().is_err());
    tile.color.source_color = hdr_color(18);
    writer.add_planar_tile_with_alpha(0, 0, &tile).unwrap();
    let image = crate::decode_planar_with_alpha(&writer.finish().unwrap()).unwrap();
    assert!(image.premultiplied);
    assert_eq!(image.alpha_bit_depth, 12);
    assert_eq!(image.color.source_color, tile.color.source_color);
    assert_eq!(image.alpha.last(), Some(&15));
}

#[test]
fn incremental_planar_alpha_honours_independent_quality_on_an_odd_edge() {
    let image = crate::AlphaImage {
        color: plane_fixture(37, 49, Format::I444p12),
        alpha: plane_fixture(37, 49, Format::I400p10).bytes,
        alpha_bit_depth: 10,
        premultiplied: false,
    };
    for (color, alpha) in [
        (EncodeMode::Lossless, EncodeMode::Lossy(55)),
        (EncodeMode::Lossy(74), EncodeMode::Lossless),
    ] {
        let opts = GridEncodeOptions {
            color,
            alpha,
            ..options()
        };
        let mut writer =
            crate::GridEncoder::new_planar_with_alpha(37, 49, image.color.format, 10, false, opts)
                .unwrap();
        writer.add_planar_tile_with_alpha(0, 0, &image).unwrap();
        let file = writer.finish().unwrap();
        assert!(file == encode_grid_planar_with_alpha(&image, opts).unwrap());
        let decoded = crate::decode_planar_with_alpha(&file).unwrap();
        assert_eq!(decoded.color.format, image.color.format);
        assert_eq!(decoded.alpha_bit_depth, 10);
        assert_eq!(
            decoded.color.bytes == image.color.bytes,
            color == EncodeMode::Lossless
        );
        assert_eq!(decoded.alpha == image.alpha, alpha == EncodeMode::Lossless);
    }
}

#[test]
fn lossy_native_grid_does_not_fall_back_to_8bit_420() {
    let opts = GridEncodeOptions {
        color: EncodeMode::Lossy(76),
        ..options()
    };
    for format in [Format::I400p10, Format::I422p12, Format::I444p10] {
        let image = plane_fixture(94, 81, format);
        let bytes = encode_grid_planar(&image, opts).unwrap();
        let decoded = crate::decode_planar(&bytes).unwrap();
        assert_eq!(decoded.format, format);
        assert_eq!((decoded.width, decoded.height), (94, 81));
        assert_eq!(decoded.source_color, image.source_color);
        assert_eq!(decoded.bytes.len(), image.bytes.len());
    }
}

#[test]
fn p192_premultiplication_preserves_plane_codes_at_both_scopes() {
    use crate::{AlphaImage, decode_planar_with_alpha_and_threads};
    // Same 10-bit input as p182_grid.cc, generated in displayed coordinates.
    let plane = |channel: u32| {
        (0u32..123 * 119).flat_map(move |i| {
            let (x, y) = (i % 123, i / 123);
            let tile = x / 64 + 2 * (y / 64);
            let sample = (57 * (x % 64) + 39 * (y % 64) + 55 * channel + 193 * tile) % 1024;
            (sample as u16).to_le_bytes()
        })
    };
    let image = AlphaImage {
        color: crate::PlanarImage {
            width: 123,
            height: 119,
            format: Format::I444p10,
            source_color: heif_pixels::ENCODE_COLOR,
            bytes: (0..3).flat_map(plane).collect(),
        },
        alpha: plane(6).collect(),
        alpha_bit_depth: 10,
        premultiplied: true,
    };
    let verify = |data: &[u8], canvas: bool| {
        let index = ImageIndex::parse(data).unwrap();
        let mut count = 0;
        for r in index.references().filter(|r| &r.kind == b"prem") {
            assert_eq!(r.from == index.primary_id(), canvas);
            assert_eq!(index.alpha_image_id(r.from).unwrap(), Some(r.to));
            count += 1;
        }
        assert_eq!(count, if canvas { 1 } else { 4 });
        for threads in [1, 4] {
            let result = decode_planar_with_alpha_and_threads(data, threads).unwrap();
            assert!(result.premultiplied);
            assert!(result.color.bytes == image.color.bytes);
            assert!(result.alpha == image.alpha);
        }
    };
    let data = encode_grid_planar_with_alpha(
        &image,
        GridEncodeOptions {
            tile_size: (64, 64),
            ..options()
        },
    )
    .unwrap();
    verify(&data, true);
    let ext = if cfg!(heif_av1) { "avif" } else { "heic" };
    if let Some(path) = std::env::var_os("HEIF_P19_GRID_OUTPUT") {
        std::fs::write(
            std::path::Path::new(&path).join(format!("canvas.{ext}")),
            data,
        )
        .unwrap();
    }
    // The optional upstream file is generated by p192_grid.py.
    if let Some(path) = std::env::var_os("HEIF_P19_GRID_INPUT") {
        let file = std::path::Path::new(&path).join(format!("tile.{ext}"));
        verify(&std::fs::read(file).unwrap(), false);
    }
}
