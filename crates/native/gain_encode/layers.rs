// SPDX-License-Identifier: LGPL-3.0-or-later
//! Submit visible rectangles backwards. Compare against the full-canvas writer.
use super::*;
use crate::{DerivedDecoder, GridEncodeOptions, GridEncoder, PlanarImage};
use GridTransform::{Crop, Mirror, Rotate};

fn options(tile_size: (u32, u32)) -> GridEncodeOptions {
    GridEncodeOptions {
        tile_size,
        color: EncodeMode::Lossless,
        ..Default::default()
    }
}

enum Samples {
    Rgb,
    Gray,
    Alpha10,
}

fn grid((w, h): (u32, u32), (tw, th): (u32, u32), bytes: &[u8], input: Samples) -> GridEncoder {
    let opts = options((tw, th));
    let (mut encoder, bpp) = match input {
        Samples::Alpha10 => (GridEncoder::new_alpha(w, h, 10, opts).unwrap(), 2),
        Samples::Gray => (
            GridEncoder::new_planar(w, h, Format::I400, opts).unwrap(),
            1,
        ),
        Samples::Rgb => (GridEncoder::new(w, h, opts).unwrap(), 3),
    };
    for y in (0..encoder.rows()).rev() {
        for x in (0..encoder.columns()).rev() {
            let (width, height) = encoder.tile_dimensions(x, y).unwrap();
            let mut rect = Vec::new();
            for row in y * th..y * th + height {
                let start = (row * w + x * tw) as usize * bpp;
                rect.extend(&bytes[start..start + width as usize * bpp]);
            }
            if matches!(input, Samples::Gray) {
                let tile = PlanarImage {
                    width,
                    height,
                    format: Format::I400,
                    bytes: rect,
                    source_color: heif_pixels::ENCODE_COLOR,
                };
                encoder.add_planar_tile(x, y, &tile).unwrap();
            } else {
                encoder.add_tile(x, y, &rect).unwrap();
            }
        }
    }
    encoder
}

fn save(label: &str, data: &[u8]) {
    if let Some(root) = std::env::var_os("HEIF_P20_LAYERS_OUTPUT") {
        let ext = if cfg!(heif_av1) { "avif" } else { "heic" };
        std::fs::write(
            std::path::Path::new(&root).join(format!("{label}.{ext}")),
            data,
        )
        .unwrap();
    }
}

// Compare coordinates and every visible plane with a whole-image decode,
// including chroma planes and the row stride at partial edges.
fn verify_rectangles(layer: &DerivedDecoder<'_>) {
    let t = layer.tiling();
    let full = layer.decode_planar_with_threads(4).unwrap();
    let mut pixels = 0;
    for row in 0..t.rows {
        for col in 0..t.columns {
            let Some((x, y, w, h)) = t.visible_rect(col, row) else {
                assert!(layer.decode_visible_tile_planar(col, row).is_err());
                continue;
            };
            let tile = layer.decode_visible_tile_planar(col, row).unwrap();
            assert_eq!(tile.format, full.format);
            assert_eq!((tile.width, tile.height), (w, h));
            let format = full.format;
            let bpp = format.bytes_per_sample();
            let mut offset = 0;
            let mut pos = 0;
            for channel in 0..format.plane_count() {
                let (sx, sy) = if channel == 0 {
                    (1, 1)
                } else {
                    (format.chroma_divisor(), format.chroma_divisor_y())
                };
                let stride = (full.width as usize).div_ceil(sx) * bpp;
                let len = (w as usize).div_ceil(sx) * bpp;
                for dy in 0..(h as usize).div_ceil(sy) {
                    let start = offset + (y as usize / sy + dy) * stride + x as usize / sx * bpp;
                    assert!(tile.bytes[pos..pos + len] == full.bytes[start..start + len]);
                    pos += len;
                }
                offset += stride * (full.height as usize).div_ceil(sy);
            }
            assert_eq!(pos, tile.bytes.len());
            pixels += w * h;
        }
    }
    assert_eq!(pixels, full.width * full.height);
}

#[test]
#[cfg(heif_av1)]
#[ignore = "requires the pinned libavif test corpus"]
fn independent_writer() {
    let path = std::env::var_os("HEIF_P20_LAYER_INPUT").unwrap();
    for label in [
        "color_grid_alpha_grid_gainmap_nogrid",
        "color_grid_gainmap_different_grid",
        "color_nogrid_alpha_nogrid_gainmap_grid",
        "unsupported_gainmap_writer_version_with_extra_bytes",
    ] {
        let bytes =
            std::fs::read(std::path::Path::new(&path).join(format!("{label}.avif"))).unwrap();
        let images =
            DerivedDecoder::components(&bytes, true).unwrap_or_else(|e| panic!("{label}: {e:?}"));
        let paired = crate::decode_planar_with_alpha(&bytes).unwrap();
        assert!(images.base.decode_planar().unwrap().bytes == paired.color.bytes);
        let alpha = images.alpha.unwrap();
        assert!(alpha.decode_planar().unwrap().bytes == paired.alpha);
        for layer in [images.base, alpha, images.gain.unwrap()] {
            verify_rectangles(&layer);
        }
    }
}

#[test]
fn separate_grids_match_whole_canvas_and_allow_independent_selection() {
    let (w, h) = (132, 130);
    let count = w * h;
    let rgb = (0..count * 3)
        .map(|i| (i * 31 + i / 43) as u8)
        .collect::<Vec<_>>();
    let alpha = (0..count)
        .flat_map(|i| ((i * 17 % 1024) as u16).to_le_bytes())
        .collect::<Vec<_>>();
    let samples = (0..count / 4)
        .map(|i| (i * 71 + i / 13) as u8)
        .collect::<Vec<_>>();
    let b = grid((w, h), (64, 64), &rgb, Samples::Rgb);
    let a = grid((w, h), (128, 64), &alpha, Samples::Alpha10);
    let g = grid((66, 65), (64, 64), &samples, Samples::Gray);
    let input = gain(&samples, 66, 65, false);
    let opts = IsoEncodeOptions {
        tile_size: Some((64, 64)),
        ..lossless()
    };
    let view = IsoPresentation::default();
    for (name, ops, texture) in [
        ("edge", &[][..], &[][..]),
        ("rotate", &[Rotate(1)], &[Mirror(1), Rotate(1)]),
        (
            "crop",
            &[Crop {
                left: 2,
                top: 0,
                width: 128,
                height: 126,
            }],
            &[Crop {
                left: 0,
                top: 2,
                width: 64,
                height: 63,
            }],
        ),
    ] {
        let layered = b
            .layer(ops)
            .finish_iso(
                g.layer(texture),
                Some((a.layer(ops), false)),
                &input.metadata,
                opts.alternate,
                view,
            )
            .unwrap();
        save(name, &layered);
        let flat = encode_iso_gain_map_with_presentation(
            IsoBase::Sdr {
                rgb: &rgb,
                width: w,
                height: h,
            },
            input,
            Some(IsoAlphaInput {
                samples: &alpha,
                bit_depth: 10,
                mode: AlphaMode::Straight,
            }),
            opts,
            Some(IsoGridOptions {
                gain_tile_size: (64, 64),
                alpha_tile_size: Some((128, 64)),
                base_transforms: ops,
                gain_transforms: texture,
            }),
            1,
            view,
        )
        .unwrap();
        let raw = DerivedDecoder::components(&layered, false).unwrap();
        assert!(!raw.premultiplied);
        let mask = raw.alpha.unwrap();
        let gain = raw.gain.unwrap();
        assert_eq!(raw.base.tiling().columns, 3);
        assert_eq!(mask.tiling().columns, 2);
        assert_eq!(gain.tiling().rows, 2);
        assert!(mask.decode_planar().unwrap().bytes == alpha);
        assert!(gain.decode_planar_with_threads(4).unwrap().bytes == samples);
        let last = gain.tile_id(1, 1).unwrap();
        assert!(mask.decode_item_planar(last).is_err());
        assert!(raw.base.decode_item_planar(last).is_err());
        assert_eq!(gain.decode_item_planar(last).unwrap().bytes.len(), 64 * 64);
        assert_eq!(
            gain.decode_visible_tile_planar(1, 1).unwrap().bytes,
            samples[samples.len() - 2..]
        );
        let parts = DerivedDecoder::components(&layered, true).unwrap();
        verify_rectangles(&parts.base);
        verify_rectangles(parts.alpha.as_ref().unwrap());
        verify_rectangles(parts.gain.as_ref().unwrap());
        assert_eq!(
            parts.base.tiling().visible_size(),
            GridTransform::display_size((w, h), ops).unwrap()
        );
        assert_eq!(
            parts.gain.unwrap().tiling().visible_size(),
            GridTransform::display_size((66, 65), texture).unwrap()
        );
        assert!(
            decode_iso_hdr_rgba_with_threads(&layered, 4)
                .unwrap()
                .rgba16_le
                == decode_iso_hdr_rgba(&flat).unwrap().rgba16_le
        );
        assert!(
            layered == flat,
            "{name}: encoded grids differ from full input"
        );
        #[cfg(not(heif_av1))]
        {
            let apple = b
                .layer(ops)
                .finish_apple(g.layer(texture), Some((a.layer(ops), false)), 4.0)
                .unwrap();
            save(&format!("apple-{name}"), &apple);
            let d = DerivedDecoder::components(&apple, false).unwrap();
            assert!(d.gain.unwrap().decode_planar().unwrap().bytes == samples);
            assert!(
                crate::decode_hdr_rgba(&apple).unwrap().rgba16_le
                    == crate::decode_hdr_rgba_with_threads(&apple, 4)
                        .unwrap()
                        .rgba16_le
            );
        }
    }
}

#[test]
fn independent_coverage_validates_depth_padding_and_retries() {
    let opts = options((64, 64));
    assert!(GridEncoder::new_alpha(67, 65, 9, opts).is_err());
    assert!(
        GridEncoder::new_alpha(
            67,
            65,
            10,
            GridEncodeOptions {
                alpha: EncodeMode::Lossy(101),
                ..opts
            }
        )
        .is_err()
    );
    let mut a = GridEncoder::new_alpha(67, 65, 12, opts).unwrap();
    assert!(a.add_tile(1, 1, &[0; 5]).is_err());
    assert!(a.add_tile(1, 1, &[0, 16, 0, 1, 0, 0]).is_err());
    assert_eq!(a.remaining(), 4);
    a.add_tile(1, 1, &[255, 15, 1, 0, 2, 0]).unwrap();
    assert!(a.add_tile(1, 1, &[0; 6]).is_err());
    for (x, y) in [(0, 1), (1, 0), (0, 0)] {
        a.add_tile(x, y, &[17, 12].repeat(4096)).unwrap();
    }
    let base = grid((67, 65), (64, 64), &vec![127; 67 * 65 * 3], Samples::Rgb);
    let file = base
        .layer(&[])
        .finish_with_alpha(a.layer(&[]), false)
        .unwrap();
    let parts = DerivedDecoder::components(&file, true).unwrap();
    let mask = parts.alpha.unwrap();
    let last = mask.decode_visible_tile_planar(1, 1).unwrap();
    assert_eq!(last.format, Format::I400p12);
    assert_eq!(last.bytes, [255, 15, 1, 0, 2, 0]);
    assert_eq!(
        mask.decode_tile_planar(0, 0).unwrap().bytes,
        [17, 12].repeat(4096)
    );
    verify_rectangles(&mask);
}

#[test]
fn masks_may_have_different_stored_coordinates() {
    let rgb = grid((132, 130), (64, 64), &vec![0; 132 * 130 * 3], Samples::Rgb);
    let alpha = grid((130, 132), (64, 128), &vec![100; 132 * 130], Samples::Gray);
    let base = rgb.layer(&[]);
    assert!(base.finish_with_alpha(alpha.layer(&[]), true).is_err());
    assert!(base.finish_with_alpha(base, true).is_err());
    let file = base
        .finish_with_alpha(alpha.layer(&[Rotate(1)]), true)
        .unwrap();
    for process in [false, true] {
        let images = DerivedDecoder::components(&file, process).unwrap();
        assert!(images.premultiplied && images.gain.is_none());
        let a = images.alpha.unwrap();
        assert_eq!(
            a.tiling().visible_size(),
            if process { (132, 130) } else { (130, 132) }
        );
        assert!(a.decode_planar().unwrap().bytes.iter().all(|&v| v == 100));
    }
    // Invalid compressed coverage must not prevent random access to colour.
    let mut bad = file.clone();
    let mask = ImageIndex::parse(&file)
        .unwrap()
        .derived_components()
        .unwrap()
        .alpha
        .unwrap();
    let bytes = mask.nodes()[0].item.data.as_ref();
    let pos = bytes.as_ptr() as usize - file.as_ptr() as usize;
    bad[pos..pos + bytes.len()].fill(0);
    let parts = DerivedDecoder::components(&bad, false).unwrap();
    assert!(parts.base.decode_tile_planar(0, 0).is_ok());
    let a = parts.alpha.unwrap();
    assert!(a.decode_tile_planar(0, 0).is_err());
    assert!(a.decode_tile_planar(1, 0).is_ok());
}

#[test]
fn inline_mask_and_three_channel_texture_reuse_their_packets() {
    let mut base = GridEncoder::new_rgba(128, 128, true, options((64, 64))).unwrap();
    let texture = (0..64 * 64 * 3).map(|i| (i * 79) as u8).collect::<Vec<_>>();
    let gain_grid = grid((64, 64), (64, 64), &texture, Samples::Rgb);
    let mut metadata = gain(&texture, 64, 64, false).metadata;
    metadata.channels = 3;
    metadata.gain_map_max = [1.0, 1.5, 2.0];
    let write = |grid: &GridEncoder| {
        grid.layer(&[]).finish_iso(
            gain_grid.layer(&[]),
            None,
            &metadata,
            lossless().alternate,
            IsoPresentation::default(),
        )
    };
    assert!(matches!(write(&base), Err(Invalid("incomplete grid"))));
    for y in 0..2 {
        for x in 0..2 {
            base.add_tile(x, y, &[30, 60, 90, 132].repeat(4096))
                .unwrap();
        }
    }
    let full = write(&base).unwrap();
    save("inline", &full);
    let parts = DerivedDecoder::components(&full, true).unwrap();
    assert!(parts.premultiplied);
    assert_eq!(parts.gain.unwrap().decode_rgb().unwrap().rgb, texture);
    assert_eq!(
        parts.alpha.unwrap().decode_tile_planar(1, 1).unwrap().bytes,
        [132; 4096]
    );
    assert!(decode_iso_hdr_rgba(&full).is_ok());
    let layer = base.layer(&[]);
    assert!(matches!(
        layer.finish_with_alpha(layer, false),
        Err(Invalid("duplicate grid alpha"))
    ));
    let incomplete = GridEncoder::new(64, 64, options((64, 64))).unwrap();
    assert!(matches!(
        layer.finish_iso(
            incomplete.layer(&[]),
            None,
            &metadata,
            lossless().alternate,
            IsoPresentation::default()
        ),
        Err(Invalid("incomplete auxiliary grid"))
    ));
    assert!(matches!(
        layer.finish_iso(
            layer,
            None,
            &metadata,
            lossless().alternate,
            IsoPresentation::default()
        ),
        Err(Invalid("auxiliary grid has alpha"))
    ));
}

#[path = "layers/p218.rs"]
mod p218;

#[path = "layers/p223.rs"]
mod p223;
