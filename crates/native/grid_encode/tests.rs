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
