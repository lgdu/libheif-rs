// SPDX-License-Identifier: LGPL-3.0-or-later
//! Independent coordinates for transformed coverage and a full-resolution control.
use super::*;
use crate::{DerivedDecoder, decode_planar_with_alpha};
use heif_core::GridTransform::{Crop, Rotate};

fn save(name: &str, suffix: &str, data: &[u8]) {
    if let Some(root) = std::env::var_os("HEIF_P223_OUTPUT") {
        let codec = if cfg!(heif_av1) { "avif" } else { "heic" };
        std::fs::write(
            std::path::Path::new(&root).join(format!("{name}.{codec}.{suffix}")),
            data,
        )
        .unwrap();
    }
}

fn coverage(depth: u8, x: u32, y: u32) -> u16 {
    let m = (1 << depth) - 1;
    match (x + 3 * y) % 19 {
        0 => 0,
        1 => m as u16,
        _ => ((x * 29 + y * 53 + 7 * x * y) % m) as u16,
    }
}

fn raster(size: (u32, u32), depth: u8, at: impl Fn(u32, u32) -> u16) -> Vec<u8> {
    let mut bytes = Vec::new();
    for y in 0..size.1 {
        for x in 0..size.0 {
            bytes.extend_from_slice(&at(x, y).to_le_bytes()[..usize::from(depth).div_ceil(8)]);
        }
    }
    bytes
}

#[test]
fn p223_reverse_with_transformed_independent_coverage() {
    let image = HdrImage {
        width: W,
        height: H,
        headroom: 4.,
        rgb16_le: (0..W * H * 3)
            .flat_map(|i| ((i * 137 + i / 11 * 13) as u16).to_le_bytes())
            .collect(),
    };
    let samples = texture(88, 96);
    let mut gain = gain10(&samples, 88, 96);
    gain.metadata.base_hdr_headroom = 2.;
    gain.metadata.alternate_hdr_headroom = 0.;
    gain.metadata.use_base_colour_space = false;
    let options = IsoEncodeOptions {
        tile_size: Some((128, 128)),
        threads: 2,
        alternate: Nclx {
            transfer: 13,
            ..lossless().alternate
        },
        ..lossless()
    };
    let grids = IsoGridOptions {
        base_transforms: &[Rotate(1)],
        gain_transforms: &[],
        gain_tile_size: (64, 64),
        alpha_tile_size: Some((64, 64)),
    };
    for (transfer, depth, mode) in [
        (HdrTransfer::Pq, 8, AlphaMode::Straight),
        (HdrTransfer::Pq, 10, AlphaMode::Premultiplied),
        (HdrTransfer::Hlg, 12, AlphaMode::Straight),
        (HdrTransfer::Hlg, 10, AlphaMode::Premultiplied),
    ] {
        let name = format!("{transfer:?}-{depth}");
        let base = IsoBase::Hdr {
            image: &image,
            source: HdrPrimaries::Bt2020,
            transfer,
        };
        let original = raster((85, 99), depth, |x, y| coverage(depth, x, y));
        let separate = IsoAlphaGrid {
            plane: IsoAlphaInput {
                samples: &original,
                bit_depth: depth,
                mode,
            },
            size: (85, 99),
            transforms: &[
                Crop {
                    left: 2,
                    top: 4,
                    width: 79,
                    height: 91,
                },
                Rotate(1),
            ],
        };
        let prem = mode == AlphaMode::Premultiplied;
        let file = separate
            .encode_iso_gain_map_rgb10(base, gain, options, grids, 2, Default::default())
            .unwrap();
        // The visible mask pixel (u,v) comes from (80-v,4+u), in a
        // different crop and orientation from the primary.
        let at = |u, v| coverage(depth, 80 - v, 4 + u);
        let expected = |x: u32, y: u32| at(x * 91 / H, y * 79 / W);
        let flat = raster((W, H), depth, |x, y| expected(y, W - 1 - x));
        let control = encode_iso_gain_map_rgb10(
            base,
            gain,
            Some(IsoAlphaInput {
                samples: &flat,
                ..separate.plane
            }),
            options,
            Some(grids),
            1,
            Default::default(),
        )
        .unwrap();
        let mask = DerivedDecoder::components(&file, true)
            .unwrap()
            .alpha
            .unwrap()
            .decode_planar()
            .unwrap();
        assert_eq!((mask.width, mask.height), (91, 79));
        assert!(mask.bytes == raster((91, 79), depth, at));
        let joined = decode_planar_with_alpha(&file).unwrap();
        assert_eq!(
            (
                joined.color.width,
                joined.color.height,
                joined.alpha_bit_depth,
                joined.premultiplied
            ),
            (H, W, depth, prem)
        );
        assert!(joined.alpha == raster((H, W), depth, expected));
        let matched = decode_planar_with_alpha(&control).unwrap();
        assert!(matched.color.bytes == joined.color.bytes && matched.alpha == joined.alpha);
        assert!(
            decode_iso_gain_map_rgb10_with_threads(&file, 4)
                .unwrap()
                .rgb10_le
                == samples
        );
        save(&name, "scaled", &file);
        save(&name, "control", &control);
        save(&name, "alpha", &joined.alpha);
        for stops in [0., 1., 2.] {
            let render = |data: &[u8], threads| {
                decode_iso_hdr_rgba_with_options(
                    data,
                    IsoHdrOptions {
                        display_headroom_stops: Some(stops),
                        output_primaries: Some(HdrPrimaries::Srgb),
                        threads,
                    },
                )
                .unwrap()
            };
            let reference = render(&control, 1);
            save(&name, &format!("s{stops}"), &reference.rgba16_le);
            for workers in [1, 4] {
                let out = render(&file, workers);
                assert_eq!(
                    (out.width, out.height, out.headroom),
                    (H, W, reference.headroom)
                );
                assert!(out.rgba16_le == reference.rgba16_le);
                for (i, p) in out.rgba16_le.chunks_exact(8).enumerate() {
                    let code = u32::from(expected(i as u32 % H, i as u32 / H));
                    let max = (1u32 << depth) - 1;
                    assert_eq!(u32::from(le(&p[6..])), (code * 65535 + max / 2) / max);
                    if prem && code == 0 {
                        assert_eq!(&p[..6], &[0; 6]);
                    }
                }
            }
        }
    }
}
