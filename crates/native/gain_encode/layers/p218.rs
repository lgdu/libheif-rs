// SPDX-License-Identifier: LGPL-3.0-or-later
//! Compare transformed grids with independently permuted lossless rasters.
use super::*;
use crate::{HdrPrimaries, IsoHdrOptions, decode_iso_hdr_rgba_with_options};

fn aperture(w: i32, h: i32, dx: i32, dy: i32) -> GridTransform {
    let mut bytes = [0; 32];
    for (out, n) in bytes.chunks_exact_mut(4).zip([w, 1, h, 1, dx, 10, dy, 10]) {
        out.copy_from_slice(&n.to_be_bytes());
    }
    GridTransform::CleanAperture(bytes)
}

// The base and mask rotate counterclockwise. The gain is reflected
// left/right before a clockwise turn. Address the coded rasters directly
// without sharing the decoder's clap, orientation or tiling implementation.
fn raster(data: &[u8], bpp: usize, w: u32, h: u32, gain: bool) -> Vec<u8> {
    let mut out = Vec::new();
    for y in 0..w {
        for x in 0..h {
            let (stride, u, v) = if gain {
                (86, 2 + w - 1 - y, 4 + h - 1 - x)
            } else {
                (132, 4 + w - 1 - y, 8 + x)
            };
            let i = (v * stride + u) as usize * bpp;
            out.extend_from_slice(&data[i..i + bpp]);
        }
    }
    out
}

#[test]
fn p218_fractional_clap_and_cross_gamut_coverage() {
    let rgb: Vec<_> = (0..132 * 130 * 3)
        .map(|i| (i * 31 + i / 113) as u8)
        .collect();
    let alpha: Vec<_> = (0..132 * 130)
        .flat_map(|i| ((i * 59 % 1024) as u16).to_le_bytes())
        .collect();
    let samples: Vec<_> = (0..86 * 86 * 3).map(|i| (i * 23 + i / 89) as u8).collect();
    let b = grid((132, 130), (64, 64), &rgb, Samples::Rgb);
    let a = grid((132, 130), (128, 64), &alpha, Samples::Alpha10);
    let g = grid((86, 86), (64, 64), &samples, Samples::Rgb);
    let mut metadata = gain(&samples, 86, 86, false).metadata;
    metadata.use_base_colour_space = false;
    metadata.channels = 3;
    metadata.gain_map_max = [1.25, 1.75, 2.];
    metadata.gamma = [1., 1.25, 0.75];
    let alternate = Nclx {
        primaries: 9,
        ..lossless().alternate
    };
    let view = IsoPresentation::default();
    // First pixel at (4.2, 8.2) in the base and (2.2, 3.8) in the map.
    let ops = &[aperture(120, 114, -18, 2), Rotate(1)];
    let displayed_rgb = raster(&rgb, 3, 120, 114, false);
    let displayed_alpha = raster(&alpha, 2, 120, 114, false);
    let flat_b = grid((114, 120), (64, 64), &displayed_rgb, Samples::Rgb);
    let flat_a = grid((114, 120), (64, 64), &displayed_alpha, Samples::Alpha10);
    for (name, w, h, dx, dy) in [
        ("uniform", 80, 76, -8, -12),
        ("nonuniform", 79, 75, -13, -17),
    ] {
        let gain_ops = &[aperture(w, h, dx, dy), Mirror(1), Rotate(3)];
        let file = b.layer(ops).finish_iso(
            g.layer(gain_ops),
            Some((a.layer(ops), false)),
            &metadata,
            alternate,
            view,
        );
        if name == "nonuniform" && !cfg!(heif_av1) {
            assert!(file.is_err(), "HEIC requires equal display aspect ratios");
            continue;
        }
        let file = file.unwrap();
        let (w, h) = (w as u32, h as u32);
        let displayed_gain = raster(&samples, 3, w, h, true);
        let flat_g = grid((h, w), (64, 64), &displayed_gain, Samples::Rgb);
        let control = flat_b
            .layer(&[])
            .finish_iso(
                flat_g.layer(&[]),
                Some((flat_a.layer(&[]), false)),
                &metadata,
                alternate,
                view,
            )
            .unwrap();
        if let Some(root) = std::env::var_os("HEIF_P218_LAYERS_OUTPUT") {
            let ext = if cfg!(heif_av1) { "avif" } else { "heic" };
            for (mode, data) in [("grid", &file), ("control", &control)] {
                std::fs::write(
                    std::path::Path::new(&root).join(format!("{name}-{mode}.{ext}")),
                    data,
                )
                .unwrap();
            }
        }
        let parts = DerivedDecoder::components(&file, true).unwrap();
        assert!(parts.base.decode_rgb().unwrap().rgb == displayed_rgb);
        assert!(parts.alpha.unwrap().decode_planar().unwrap().bytes == displayed_alpha);
        assert!(parts.gain.unwrap().decode_rgb().unwrap().rgb == displayed_gain);
        for (stops, primaries) in [
            (0., HdrPrimaries::Srgb),
            (1., HdrPrimaries::DisplayP3),
            (2., HdrPrimaries::Bt2020),
        ] {
            let render = |data: &[u8], threads| {
                decode_iso_hdr_rgba_with_options(
                    data,
                    IsoHdrOptions {
                        threads,
                        display_headroom_stops: Some(stops),
                        output_primaries: Some(primaries),
                    },
                )
                .unwrap()
            };
            let reference = render(&control, 1);
            assert_eq!((reference.width, reference.height), (114, 120));
            if let Some(root) = std::env::var_os("HEIF_P218_LAYERS_OUTPUT") {
                let ext = if cfg!(heif_av1) { "avif" } else { "heic" };
                let path = std::path::Path::new(&root).join(format!("{name}-{stops}.{ext}.rgba"));
                std::fs::write(path, &reference.rgba16_le).unwrap();
            }
            for threads in [1, 4] {
                let actual = render(&file, threads);
                assert_eq!(
                    (actual.width, actual.height, actual.headroom),
                    (114, 120, reference.headroom)
                );
                let first = actual
                    .rgba16_le
                    .iter()
                    .zip(&reference.rgba16_le)
                    .position(|(a, b)| a != b);
                assert_eq!(actual.rgba16_le.len(), 114 * 120 * 8);
                assert_eq!(first, None, "{name} {stops} {primaries:?} {threads}");
            }
        }
    }
}
