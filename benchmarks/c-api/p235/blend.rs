// SPDX-License-Identifier: LGPL-3.0-or-later
//! Nested iovl, alternating two hidden ICC inputs and premultiplied layers.
use heif_core::{
    ImageIndex, OverlayInput,
    OverlayItem::{Canvas, Coded},
    OverlayLayer as L, mux_overlay_graph_with_icc,
};
use std::{env, fs};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = env::args().collect::<Vec<_>>();
    let codec = &args[1];
    let a = fs::read("source-a.icc")?;
    let b = fs::read("source-b.icc")?;
    let output = fs::read("output.icc")?;
    let mut files = Vec::new();
    macro_rules! exercise {
        ($lib:ident) => {{
            use $lib::*;
            for id in 0..3 {
                let bytes = fs::read(format!("src{id}.rgba"))?;
                let rgb = bytes
                    .chunks_exact(4)
                    .flat_map(|p| p[..3].iter().copied())
                    .collect::<Vec<_>>();
                let alpha = bytes.chunks_exact(4).map(|p| p[3]).collect::<Vec<_>>();
                let mut layer = encode_lossless(&rgb, 64, 64)?;
                // RGB matrix 0, primaries and transfer supplied by the layer ICC.
                let off = layer.windows(4).position(|s| s == b"nclx").unwrap() + 4;
                layer[off..off + 7].copy_from_slice(&[0, 2, 0, 2, 0, 0, 128]);
                let mask = encode_planar(
                    &PlanarImage {
                        width: 64,
                        height: 64,
                        format: Format::I400,
                        bytes: alpha,
                        source_color: heif_pixels::ENCODE_COLOR,
                    },
                    EncodeMode::Lossless,
                )?;
                files.push((layer, mask));
            }
            let coded = |i: usize| {
                Coded(OverlayInput {
                    color: &files[i].0,
                    alpha: Some(&files[i].1),
                    premultiplied: i == 1,
                })
            };
            let profiles = [
                (1, a.as_slice()),
                (2, b.as_slice()),
                (3, a.as_slice()),
                (4, b.as_slice()),
                (5, a.as_slice()),
                (6, b.as_slice()),
            ];
            let items = [
                Canvas {
                    size: (69, 72),
                    background: [0; 4],
                    layers: &[L { id: 4, x: 2, y: 0 }, L { id: 2, x: -3, y: 5 }],
                    transforms: &[],
                },
                Canvas {
                    size: (64, 60),
                    background: [0; 4],
                    layers: &[
                        L {
                            id: 5,
                            x: -1,
                            y: -2,
                        },
                        L { id: 3, x: -2, y: 1 },
                    ],
                    transforms: &[],
                },
                Canvas {
                    size: (65, 64),
                    background: [0; 4],
                    layers: &[L { id: 6, x: 1, y: -3 }],
                    transforms: &[],
                },
                coded(0),
                coded(1),
                coded(2),
            ];
            let image = mux_overlay_graph_with_icc(&items, &[], &profiles)?;
            let idx = ImageIndex::parse(&image)?;
            assert_eq!(idx.items().len(), 9);
            for i in idx.items() {
                assert_eq!(i.hidden, i.id != 1);
            }
            assert_eq!(image.windows(8).filter(|x| *x == b"colrprof").count(), 2);
            fs::write(format!("overlay.{codec}"), &image)?;
            let decoder = OverlayDecoder::new(&image, true)?;
            let target = IccTarget::from_profile(&output, IccIntent::RelativeColorimetric)?;
            for (h, n) in [(1., 0), (1., 65), (0., 1), (129., 1), (f32::NAN, 1)] {
                assert!(decoder.compose_icc16(&target, h, n).is_err());
            }
            for h in [1, 2] {
                let one = decoder.compose_icc16(&target, h as f32, 1)?;
                let four = decoder.compose_icc16(&target, h as f32, 4)?;
                assert_eq!(
                    (one.width, one.height, one.bit_depth, one.format),
                    (69, 72, 16, WideFormat::RgbaLe)
                );
                assert!(one.bytes == four.bytes);
                fs::write(format!("blend-{h}.rgba"), one.bytes)?;
            }
        }};
    }
    if codec == "avif" {
        exercise!(heif_avif)
    } else {
        exercise!(heif_heic)
    }
    Ok(())
}
