// SPDX-License-Identifier: LGPL-3.0-or-later
//! Encode a transparent ISO gain-map pair and render each linear output.
//! gain.py compares the resulting file and pixels against libheif and C++.
use heif_core::{ImageIndex, IsoGainMapMetadata, Nclx};
use heif_pixels::{AlphaMode, EncodeMode};
use std::{env, fs};

const PIXELS: usize = 128 * 64;

fn main() {
    let args: Vec<_> = env::args().collect();
    let transfer = &args[2];
    let depth: u8 = args[3].parse().unwrap();
    let prem = args[4] == "prem";
    let channels: u8 = args[5].parse().unwrap();
    let hdr = transfer != "sdr";
    let (w, h) = if channels == 1 { (64, 32) } else { (54, 27) };
    let gain: Vec<_> = (0..w * h * u32::from(channels))
        .map(|i| (i * 29 + 31) as u8)
        .collect();
    let alpha: Vec<_> = (0..PIXELS)
        .flat_map(|i| {
            ((i as u16) & ((1 << depth) - 1))
                .to_le_bytes()
                .into_iter()
                .take(if depth == 8 { 1 } else { 2 })
        })
        .collect();
    let metadata = IsoGainMapMetadata {
        channels,
        use_base_colour_space: true,
        base_hdr_headroom: if hdr { 2. } else { 0. },
        alternate_hdr_headroom: if hdr { 0. } else { 2. },
        gain_map_min: [0.; 3],
        gain_map_max: if channels == 1 {
            [1.; 3]
        } else {
            [1., 1.25, 1.5]
        },
        gamma: [1.; 3],
        base_offset: [1. / 64.; 3],
        alternate_offset: [0.; 3],
    };
    macro_rules! verify {
        ($codec:ident) => {{
            use $codec::{
                HdrImage, HdrPrimaries, HdrTransfer, IsoAlphaInput, IsoBase, IsoEncodeOptions,
                IsoGainInput, IsoHdrOptions,
            };
            let sdr = [170u8, 92, 45].repeat(PIXELS);
            let linear = HdrImage {
                width: 128,
                height: 64,
                headroom: 4.,
                // Achromatic HDR isolates signal-domain association from
                // the encoder's 2x2 chroma filter.
                rgb16_le: (0..PIXELS)
                    .flat_map(|i| [8192 + (i as u16 % 32) * 1024; 3])
                    .flat_map(u16::to_le_bytes)
                    .collect(),
            };
            let base = if hdr {
                IsoBase::Hdr {
                    image: &linear,
                    source: HdrPrimaries::Bt2020,
                    transfer: if transfer == "pq" {
                        HdrTransfer::Pq
                    } else {
                        HdrTransfer::Hlg
                    },
                }
            } else {
                IsoBase::Sdr {
                    width: 128,
                    height: 64,
                    rgb: &sdr,
                }
            };
            let options = IsoEncodeOptions {
                base: EncodeMode::Lossless,
                gain: EncodeMode::Lossless,
                threads: 1,
                tile_size: (!hdr && channels == 3).then_some((64, 64)),
                alternate: Nclx {
                    primaries: if hdr { 1 } else { 9 },
                    transfer: if hdr { 13 } else { 16 },
                    matrix: if hdr { 6 } else { 9 },
                    full_range: hdr,
                },
            };
            let file = $codec::encode_iso_gain_map_with_alpha(
                base,
                IsoGainInput {
                    width: w,
                    height: h,
                    samples: &gain,
                    metadata,
                },
                IsoAlphaInput {
                    samples: &alpha,
                    bit_depth: depth,
                    mode: AlphaMode::from(prem),
                },
                options,
            )
            .unwrap();
            fs::write("source.heif", &file).unwrap();
            let index = ImageIndex::parse(&file).unwrap();
            let item = index.iso_gain_map().unwrap().unwrap();
            assert_eq!(item.metadata, metadata);
            assert_eq!(item.alternate_color, Some(options.alternate));
            assert_eq!(
                index.iso_primary_grid().unwrap().tiles.len(),
                if options.tile_size.is_some() { 2 } else { 1 }
            );
            let map = if channels == 1 {
                $codec::decode_iso_gain_map(&file).unwrap().samples
            } else {
                $codec::decode_iso_gain_map_rgb(&file).unwrap().rgb
            };
            assert!(map == gain, "gain texture changed");
            for threads in [1, 4] {
                let image = $codec::decode_iso_hdr_rgba_with_options(
                    &file,
                    IsoHdrOptions {
                        threads,
                        display_headroom_stops: Some(1.),
                        output_primaries: Some(HdrPrimaries::Bt2020),
                    },
                )
                .unwrap();
                assert_eq!((image.width, image.height, image.headroom), (128, 64, 2.));
                fs::write(format!("straight-{threads}"), &image.rgba16_le).unwrap();
                fs::write(
                    format!("prem-{threads}"),
                    image.into_premultiplied_rgba16_le().unwrap(),
                )
                .unwrap();
            }
        }};
    }
    match args[1].as_str() {
        "avif" => verify!(heif_avif),
        "heic" => verify!(heif_heic),
        _ => panic!("unexpected codec"),
    }
}
