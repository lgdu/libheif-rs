// SPDX-License-Identifier: LGPL-3.0-or-later
//! Join independent grids in display coordinates. Each leaf, grid and parent
//! has its own local axes. Replace two coded packets per layer in storage order.
use heif_core::{
    DerivedItem::{self, *},
    GridTransform::{self, *},
    ImageIndex, IsoGainMapMetadata, Nclx, RegionWriter, mux_derived_with_scaled_alpha,
};
use heif_pixels::ENCODE_COLOR;
use std::{env, fs};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn tree<'a>(data: &'a [Vec<u8>], ops: &'a [GridTransform]) -> [DerivedItem<'a>; 10] {
    [
        Identity {
            input: 2,
            transforms: ops,
        },
        Grid {
            size: (128, 128),
            inputs: &[3, 4, 5, 6],
            transforms: &[
                Crop {
                    left: 4,
                    top: 4,
                    width: 120,
                    height: 120,
                },
                Rotate(1),
            ],
        },
        Identity {
            input: 7,
            transforms: &[Rotate(1)],
        },
        Identity {
            input: 8,
            transforms: &[Rotate(2)],
        },
        Identity {
            input: 9,
            transforms: &[Rotate(3)],
        },
        Identity {
            input: 10,
            transforms: &[Mirror(1)],
        },
        Coded(&data[0]),
        Coded(&data[1]),
        Coded(&data[2]),
        Coded(&data[3]),
    ]
}

const ALT: Nclx = Nclx {
    primaries: 12,
    transfer: 13,
    matrix: 6,
    full_range: true,
};
const M: IsoGainMapMetadata = IsoGainMapMetadata {
    base_hdr_headroom: 2.,
    alternate_hdr_headroom: 0.,
    use_base_colour_space: false,
    channels: 3,
    gain_map_min: [0., -0.125, -0.25],
    gain_map_max: [2., 1.25, 1.5],
    gamma: [1., 0.5, 1.25],
    base_offset: [0., 1. / 64., 1. / 32.],
    alternate_offset: [1. / 64., 0., 1. / 32.],
};

fn join(b: &[Vec<u8>], g: &[Vec<u8>], a: &[Vec<u8>], width: u32, height: u32) -> Result<Vec<u8>> {
    let base = tree(
        b,
        &[
            Crop {
                left: 4,
                top: 2,
                width: 108,
                height: 114,
            },
            Mirror(0),
        ],
    );
    let outer = [
        Crop {
            left: 15,
            top: 23,
            width,
            height,
        },
        Mirror(1),
    ];
    let gain = tree(g, &outer);
    let alpha = tree(
        a,
        &[
            Crop {
                left: 9,
                top: 17,
                width: 89,
                height: 97,
            },
            Rotate(3),
        ],
    );
    Ok(mux_derived_with_scaled_alpha(
        &base,
        (&alpha, false),
        (&gain, &M, ALT),
        Default::default(),
    )?)
}
fn edit(input: &[u8], step: u32) -> Result<Vec<u8>> {
    let idx = ImageIndex::parse(input)?;
    let mut out = RegionWriter::new(input)?;
    let mut edited = Vec::new();
    for root in [1, 11, 22] {
        let pos = if step == 1 { (0, 0) } else { (1, 1) };
        let offset = if step == 1 { 0 } else { 3 };
        let src = root + 6 + if step == 1 { 1 } else { 2 };
        let donor = idx.resolve(src)?;
        out.replace_tile(root, &[pos], &donor)?;
        assert!(out.replace_tile(root, &[pos], &donor).is_err());
        assert!(out.replace_tile(root, &[(3, 0)], &donor).is_err());
        edited.push((root + 6 + offset, src));
    }
    let bytes = out.write()?;
    let after = ImageIndex::parse(&bytes)?;
    assert_eq!(idx.items(), after.items());
    assert!(idx.references().eq(after.references()));
    assert_eq!(idx.iso_rendition_order()?, after.iso_rendition_order()?);
    for root in [1, 11, 22] {
        for id in root + 6..root + 10 {
            let from = edited.iter().find(|p| p.0 == id).map_or(id, |p| p.1);
            assert_eq!(idx.resolve(from)?.data, after.resolve(id)?.data);
            assert_eq!(idx.resolve(id)?.data != after.resolve(id)?.data, from != id);
        }
    }
    Ok(bytes)
}

fn main() -> Result<()> {
    let args = env::args().collect::<Vec<_>>();
    let codec = &args[1];
    let transfer = &args[2];
    let av1 = codec == "avif";
    let (gw, gh) = if av1 { (75, 79) } else { (72, 76) };
    macro_rules! evaluate {
        ($lib:ident) => {{
            use $lib::*;
            let mut b = Vec::new();
            let mut g = Vec::new();
            let mut a = Vec::new();
            for tile in 0u32..4 {
                let rgb16_le = (0u32..64 * 64 * 3)
                    .flat_map(|i| {
                        let (x, y, c) = ((i / 3) % 64, i / (64 * 3), i % 3);
                        let code = (tile * 12345
                            + x * 591
                            + y * 693
                            + (x / 8 + 2 * y / 8) * (c + 1) * 1191)
                            as u16;
                        code.to_le_bytes()
                    })
                    .collect();
                let base = encode_hdr_with_threads(
                    &HdrImage {
                        width: 64,
                        height: 64,
                        headroom: 4.,
                        rgb16_le,
                    },
                    HdrPrimaries::Bt2020,
                    if transfer == "pq" {
                        HdrTransfer::Pq
                    } else {
                        HdrTransfer::Hlg
                    },
                    EncodeMode::Lossless,
                    1,
                )?;
                let rgb = (0u32..64 * 64 * 3)
                    .map(|i| (tile * 137 + i * 29 + i / 193 * 79) as u8)
                    .collect::<Vec<_>>();
                let gain = encode_lossless(&rgb, 64, 64)?;
                let bytes = (0u32..64 * 64)
                    .flat_map(|i| {
                        (((tile * 859 + i * 83 + i / 64 * 313) % 1024) as u16).to_le_bytes()
                    })
                    .collect();
                let alpha = encode_planar(
                    &PlanarImage {
                        width: 64,
                        height: 64,
                        bytes,
                        format: Format::I400p10,
                        source_color: ENCODE_COLOR,
                    },
                    EncodeMode::Lossless,
                )?;
                for (k, bytes) in [("base", &base), ("gain", &gain), ("alpha", &alpha)] {
                    fs::write(format!("cascade-{k}-{tile}.{codec}"), bytes)?;
                }
                b.push(base);
                g.push(gain);
                a.push(alpha);
            }
            if !av1 {
                assert!(join(&b, &g, &a, 75, 79).is_err());
            }
            let mut file = join(&b, &g, &a, gw, gh)?;
            for step in 0..=2 {
                if step > 0 {
                    file = edit(&file, step)?;
                }
                let name = format!("view-{step}");
                fs::write(format!("{name}.{codec}"), &file)?;
                let idx = ImageIndex::parse(&file)?;
                let map = idx.derived_iso_gain_map()?.unwrap();
                assert_eq!(map.metadata, M);
                assert_eq!(map.alternate_color, Some(ALT));
                let layers = DerivedDecoder::components(&file, true)?;
                let base = layers.base.decode_wide(WideFormat::RgbLe)?;
                fs::write(format!("{name}.rgb10"), base.bytes)?;
                let mask = layers.alpha.unwrap().decode_planar()?;
                fs::write(format!("{name}.alpha"), mask.bytes)?;
                let gain = layers.gain.unwrap().decode_rgb()?;
                fs::write(format!("{name}.gain"), &gain.rgb)?;
                let full = decode_planar_with_alpha(&file)?;
                fs::write(format!("{name}.expanded"), &full.alpha)?;
                for threads in [1, 4] {
                    let map = decode_iso_gain_map_rgb_with_threads(&file, threads)?;
                    assert!(map.rgb == gain.rgb);
                    for output in [
                        HdrPrimaries::Srgb,
                        HdrPrimaries::DisplayP3,
                        HdrPrimaries::Bt2020,
                    ] {
                        for stops in [0, 1, 2] {
                            let result = decode_iso_hdr_rgba_with_options(
                                &file,
                                IsoHdrOptions {
                                    threads,
                                    display_headroom_stops: Some(stops as f64),
                                    output_primaries: Some(output),
                                },
                            )?;
                            assert_eq!(
                                (result.width, result.height, result.headroom),
                                (108, 114, (1u32 << stops) as f32)
                            );
                            let path = format!("{name}-{output:?}-{stops}.rgba");
                            if threads == 1 {
                                fs::write(&path, result.rgba16_le)?;
                            } else {
                                assert!(fs::read(path)? == result.rgba16_le);
                            }
                        }
                    }
                }
            }
        }};
    }
    if av1 {
        evaluate!(heif_avif)
    } else {
        evaluate!(heif_heic)
    }
    Ok(())
}
