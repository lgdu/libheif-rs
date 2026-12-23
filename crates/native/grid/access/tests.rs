// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;
use crate::{
    AlphaMode, EncodeMode, Format, GridEncodeOptions, IsoAlphaInput, IsoBase, IsoEncodeOptions,
    IsoGainInput, PlanarImage, decode, decode_rgba, decode_wide_rgba_with_precision, encode_grid,
    encode_grid_rgba, encode_iso_gain_map_with_alpha, encode_lossless, encode_planar,
};
use heif_core::{
    IsoGainMapMetadata,
    Orientation::{Mirror, Rotate},
    mux_grid_with_alpha,
};

const W: u32 = 159;
const H: u32 = 93;

fn lossless() -> GridEncodeOptions {
    GridEncodeOptions {
        tile_size: (64, 80),
        color: EncodeMode::Lossless,
        ..Default::default()
    }
}

fn pixels(alpha: bool) -> Vec<u8> {
    (0..W * H)
        .flat_map(|i| {
            let (x, y) = (i % W, i / W);
            [
                x as u8,
                y as u8,
                (x * 17 + y * 3) as u8,
                (x * 7 + y * 5) as u8,
            ]
            .into_iter()
            .take(if alpha { 4 } else { 3 })
        })
        .collect()
}

fn check_crop(pixels: &[u8], pitch: u32, rect: (u32, u32, u32, u32), crop: &[u8], unit: usize) {
    let (x, y, w, h) = rect;
    assert_eq!(crop.len(), (w * h) as usize * unit);
    for dy in 0..h {
        let src = (x + (y + dy) * pitch) as usize * unit;
        let dst = (dy * w) as usize * unit;
        let stride = w as usize * unit;
        assert_eq!(&pixels[src..src + stride], &crop[dst..dst + stride]);
    }
}

#[test]
fn asymmetric_grid_all_eight_orientations_clip_before_reversing_axes() {
    let bytes = encode_grid(&pixels(false), W, H, lossless()).unwrap();
    let stored = Grid::parse(&bytes).unwrap();
    assert!(stored.tile(3, 0).is_none());
    assert!(stored.tile(0, u32::MAX).is_none());
    for n in 0..8 {
        let mut decoder = GridDecoder::new(&bytes, true).unwrap();
        let mut grid = decoder.color.grid;
        grid.orientation.push(Rotate(n % 4));
        if n >= 4 {
            grid.orientation.push(Mirror(1));
        }
        decoder.color = Plane::new(grid).unwrap();
        let tiling = decoder.tiling();
        let (cols, rows, tw, th, w, h) = if n % 2 == 0 {
            (3, 2, 64, 80, W, H)
        } else {
            (2, 3, 80, 64, H, W)
        };
        assert_eq!(
            (
                tiling.columns,
                tiling.rows,
                tiling.tile_width,
                tiling.tile_height,
                tiling.image_width,
                tiling.image_height
            ),
            (cols, rows, tw, th, w, h)
        );
        let mut visited = vec![false; (W * H) as usize];
        for x in (0..cols).rev() {
            for y in (0..rows).rev() {
                let full = decoder.decode_tile(x, y).unwrap();
                let visible = decoder.decode_visible_tile(x, y).unwrap();
                let (left, top, width, height) = tiling.visible_rect(x, y).unwrap();
                assert_eq!((full.width, full.height), (tw, th));
                assert_eq!((visible.width, visible.height), (width, height));
                check_crop(
                    &full.rgb,
                    tw,
                    tiling.visible_crop(x, y).unwrap(),
                    &visible.rgb,
                    3,
                );
                for (i, p) in visible.rgb.chunks_exact(3).enumerate() {
                    let x0 = left + i as u32 % width;
                    let y0 = top + i as u32 / width;
                    let index = (y0 * w + x0) as usize;
                    assert!(!std::mem::replace(&mut visited[index], true));
                    let a = if n < 4 { x0 } else { w - 1 - x0 };
                    let (sx, sy) = match n % 4 {
                        0 => (a, y0),
                        1 => (W - 1 - y0, a),
                        2 => (W - 1 - a, H - 1 - y0),
                        _ => (y0, H - 1 - a),
                    };
                    assert_eq!(p, [sx as u8, sy as u8, (sx * 17 + sy * 3) as u8]);
                    if i == 0 {
                        assert_eq!(
                            decoder.tile_id(x, y).unwrap(),
                            stored.tile(sx / 64, sy / 80).unwrap().id
                        );
                    }
                }
            }
        }
        assert!(visited.iter().all(|v| *v));
        for (x, y) in [(cols, 0), (0, rows), (u32::MAX, u32::MAX)] {
            assert!(tiling.visible_rect(x, y).is_none());
            assert!(tiling.visible_crop(x, y).is_none());
            assert!(decoder.tile_id(x, y).is_err());
            assert!(decoder.decode_tile(x, y).is_err());
        }
    }
}

#[test]
fn a_bad_bitstream_is_local_to_its_tile_for_both_planes() {
    let rgba = pixels(true);
    for break_mask in [false, true] {
        let mut file = encode_grid_rgba(&rgba, W, H, true, lossless()).unwrap();
        let index = ImageIndex::parse(&file).unwrap();
        let grid = if !break_mask {
            index.grid().unwrap()
        } else {
            #[cfg(heif_av1)]
            let alpha = index.avif_alpha_grid();
            #[cfg(not(heif_av1))]
            let alpha = index.heic_alpha_grid();
            alpha.unwrap().unwrap()
        };
        let data = &grid.tiles[0].data;
        let start = data.as_ptr() as usize - file.as_ptr() as usize;
        let end = start + data.len();
        file[start..end].fill(0);
        let decoder = GridDecoder::new(&file, false).unwrap();
        assert!(decoder.has_alpha());
        assert!(decoder.is_premultiplied());
        assert!(decoder.decode_tile(2, 1).is_err());
        assert!(
            decoder
                .decode_tile_wide(2, 1, WideFormat::RgbLe, AlphaPrecision::Preserve)
                .is_err()
        );
        assert!(decoder.decode_rgb_like_libheif().is_err());
        assert!(decoder.decode_tile_rgba(0, 0).is_err());
        let good = decoder.decode_visible_tile_rgba(2, 1).unwrap();
        assert!(good.premultiplied);
        check_crop(&rgba, W, (128, 80, 31, 13), &good.rgba, 4);
        assert!(decode_rgba(&file).is_err());
    }
}

#[test]
fn wide_transparent_tiles_keep_mask_precision_and_word_order() {
    let rgb = encode_lossless(&[17, 63, 142].repeat(64 * 64), 64, 64).unwrap();
    let alpha = encode_planar(
        &PlanarImage {
            width: 64,
            height: 64,
            format: Format::I400p12,
            source_color: heif_pixels::ENCODE_COLOR,
            bytes: (0..4096u16).flat_map(u16::to_le_bytes).collect(),
        },
        EncodeMode::Lossless,
    )
    .unwrap();
    let file = mux_grid_with_alpha(&[&rgb, &rgb], (89, 53), &[&alpha, &alpha], false).unwrap();
    let decoder = GridDecoder::new(&file, true).unwrap();
    for order in [WideFormat::RgbaLe, WideFormat::RgbaBe] {
        for precision in [AlphaPrecision::Preserve, AlphaPrecision::Libheif] {
            let (all, _) = decode_wide_rgba_with_precision(&file, order, precision).unwrap();
            let (tile, prem) = decoder
                .decode_visible_tile_wide(1, 0, order, precision)
                .unwrap();
            assert!(!prem);
            assert_eq!(
                tile.bit_depth,
                if precision == AlphaPrecision::Preserve {
                    12
                } else {
                    10
                }
            );
            check_crop(&all.bytes, 89, (64, 0, 25, 53), &tile.bytes, 8);
        }
    }
}

#[test]
fn differently_tiled_coverage_exposes_the_whole_image_once() {
    let color = [42, 35, 16].repeat(128 * 64);
    let file = encode_iso_gain_map_with_alpha(
        IsoBase::Sdr {
            width: 128,
            height: 64,
            rgb: &color,
        },
        IsoGainInput {
            width: 64,
            height: 32,
            samples: &[64; 2048],
            metadata: IsoGainMapMetadata {
                base_hdr_headroom: 0.,
                alternate_hdr_headroom: 2.,
                channels: 1,
                use_base_colour_space: true,
                gain_map_min: [0.; 3],
                gain_map_max: [2.; 3],
                gamma: [1.; 3],
                base_offset: [0.; 3],
                alternate_offset: [0.; 3],
            },
        },
        IsoAlphaInput {
            samples: &[91; 8192],
            bit_depth: 8,
            mode: AlphaMode::Straight,
        },
        IsoEncodeOptions {
            tile_size: Some((64, 64)),
            base: EncodeMode::Lossless,
            ..Default::default()
        },
    )
    .unwrap();
    let d = GridDecoder::new(&file, true).unwrap();
    assert_eq!(d.color_tiling().columns, 2);
    assert_eq!(d.tiling().columns, 1);
    assert_eq!(d.tiling().tile_width, 128);
    assert!(d.tile_id(1, 0).is_ok());
    assert!(d.decode_tile_rgba(1, 0).is_err());
    let tile = d.decode_tile_rgba(0, 0).unwrap();
    assert_eq!((tile.width, tile.height), (128, 64));
    assert!(tile.rgba == decode_rgba(&file).unwrap().rgba);
}

#[test]
fn odd_mirrored_canvas_requires_cross_tile_chroma_in_compatibility_mode() {
    let opts = GridEncodeOptions {
        color: EncodeMode::Lossy(90),
        ..lossless()
    };
    // Generate an even-sized 4:2:0 grid, then exercise the odd visible
    // dimensions emitted by libheif's incremental grid writer. The AVIF
    // writer itself selects 4:4:4 for a canvas with an odd dimension.
    let pixels: Vec<_> = (0..160 * 94)
        .flat_map(|i| {
            if i % 160 < 128 {
                [255u8, 0, 0]
            } else {
                [0, 0, 255]
            }
        })
        .collect();
    let file = encode_grid(&pixels, 160, 94, opts).unwrap();
    let mut d = GridDecoder::new(&file, true).unwrap();
    assert!(d.decode_rgb_like_libheif().unwrap().rgb == decode(&file).unwrap().rgb);
    let mut grid = d.color.grid;
    (grid.width, grid.height) = (W, H);
    grid.orientation.push(Mirror(1));
    d.color = Plane::new(grid).unwrap();
    let assembled = d.decode_rgb_like_libheif().unwrap();
    let clipped = d.decode_visible_tile(0, 0).unwrap();
    assert_eq!((assembled.width, assembled.height), (W, H));
    assert_eq!(d.tiling().left_offset, 31);
    assert_eq!(d.tiling().visible_crop(0, 0), Some((33, 0, 31, 80)));
    // Last pixel before the seam receives a contribution from the
    // adjacent red tile only on the whole-image path.
    assert!(assembled.rgb[3 * 30] > clipped.rgb[3 * 30]);
}

#[cfg(heif_av1)]
#[test]
fn generic_miaf_brand_is_scoped_to_av1_grids() {
    let mut file = encode_grid(&pixels(false), W, H, lossless()).unwrap();
    // libheif 1.23.7 heif_context_encode_grid writes mif1 + mif1,miaf.
    assert_eq!(&file[8..24], b"avif\0\0\0\0mif1avif");
    file[8..12].copy_from_slice(b"mif1");
    file[20..24].copy_from_slice(b"miaf");
    assert!(GridDecoder::new(&file, false).is_ok());
    assert!(decode(&file).is_ok());
    file[20..24].copy_from_slice(b"mif1");
    assert!(GridDecoder::new(&file, false).is_err());
}
