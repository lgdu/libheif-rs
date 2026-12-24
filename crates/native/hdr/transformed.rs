// SPDX-License-Identifier: LGPL-3.0-or-later
//! Compare transformed ISO inputs to losslessly encoded display rasters.
use super::*;
use crate::{
    EncodeMode::Lossless, IsoBase, IsoEncodeOptions, IsoGainInput, PlanarImage,
    encode_hdr_with_threads, encode_iso_gain_map, encode_lossless, encode_planar,
};
use heif_core::{
    Grid,
    GridTransform::{Crop, Mirror, Rotate},
    mux_grid_with_transforms,
};

// Two 80×96 tiles. After the child operations, rotate and crop the base,
// but only crop the gain. Both final 80×48 rasters cross a tile boundary.
fn transformed(left: &[u8], right: &[u8], gain: bool) -> Vec<u8> {
    let base_ops = [
        Rotate(1),
        Crop {
            left: 6,
            top: 54,
            width: 80,
            height: 48,
        },
        Mirror(1),
    ];
    let map_ops = [Crop {
        left: 34,
        top: 22,
        width: 80,
        height: 48,
    }];
    mux_grid_with_transforms(
        &[left, right],
        heif_core::GridView {
            size: (160, 96),
            canvas: if gain { &map_ops } else { &base_ops },
            tiles: &[&[Mirror(1)], &[Rotate(2)]],
        },
        None,
    )
    .unwrap()
}

// Start at the desired output sample and undo the above operations.
fn original(x: u32, y: u32, gain: bool) -> (u32, u32) {
    let (x, y) = if gain {
        (34 + x, 22 + y)
    } else {
        (105 - y, 85 - x)
    };
    if x < 80 {
        (79 - x, y)
    } else {
        (239 - x, 95 - y)
    }
}

fn raster(tile: Option<u32>, gain: bool, channels: usize) -> Vec<u8> {
    let height = if tile.is_some() { 96 } else { 48 };
    (0..80 * height)
        .flat_map(|i| {
            let (x, y) = (i % 80, i / 80);
            let (x, y) = tile.map_or_else(|| original(x, y, gain), |t| (x + 80 * t, y));
            [x as u8, (x * 3 + y * 5) as u8, (x + y * 23) as u8]
                .into_iter()
                .take(channels)
        })
        .collect()
}

fn hdr(tile: Option<u32>) -> HdrImage {
    HdrImage {
        width: 80,
        height: if tile.is_some() { 96 } else { 48 },
        headroom: 4.,
        rgb16_le: raster(tile, false, 3)
            .into_iter()
            .flat_map(|code| (u16::from(code) * 123).to_le_bytes())
            .collect(),
    }
}

#[test]
fn independent_gain_crop_between_rotation_and_mirror() {
    let ops = [
        Rotate(1),
        Crop {
            left: 3,
            top: 5,
            width: 48,
            height: 63,
        },
        Mirror(1),
    ];
    for channels in [1, 3] {
        let samples: Vec<u8> = (0..80 * 64 * channels)
            .map(|i| (i * 31 + i / 71) as u8)
            .collect();
        let raw = if channels == 1 {
            encode_planar(
                &PlanarImage {
                    width: 80,
                    height: 64,
                    format: Format::I400,
                    source_color: heif_pixels::ENCODE_COLOR,
                    bytes: samples.clone(),
                },
                Lossless,
            )
        } else {
            encode_lossless(&samples, 80, 64)
        }
        .unwrap();
        let file = heif_core::mux_image_with_transforms(&raw, None, false, &ops).unwrap();
        let index = ImageIndex::parse(&file).unwrap();
        let (orientation, crop) = index.coded_transforms(index.primary_id()).unwrap();
        assert_eq!(crop, 1);
        let input = PrimaryImage::parse(&file).unwrap();
        let output = if channels == 1 {
            gain_pixels::<1>(input, &orientation, crop, 1, Luma::Mono)
        } else {
            gain_pixels::<3>(input, &orientation, crop, 1, Luma::Mono)
        }
        .unwrap();
        assert_eq!((output.width, output.height), (48, 63));
        for (i, pixel) in output.bytes.chunks_exact(channels).enumerate() {
            let src = ((50 - i % 48) * 80 + 74 - i / 48) * channels;
            assert_eq!(pixel, &samples[src..src + channels]);
        }
    }
}

#[test]
fn iso_base_and_gain_have_independent_display_spaces() {
    for transfer in [None, Some(HdrTransfer::Pq), Some(HdrTransfer::Hlg)] {
        let source = HdrPrimaries::Bt2020;
        let base_tile = |i| {
            match transfer {
                None => encode_lossless(&raster(Some(i), false, 3), 80, 96),
                Some(t) => encode_hdr_with_threads(&hdr(Some(i)), source, t, Lossless, 1),
            }
            .unwrap()
        };
        let base_file = transformed(&base_tile(0), &base_tile(1), false);
        let sdr = raster(None, false, 3);
        let hdr = hdr(None);
        let reference = match transfer {
            None => IsoBase::Sdr {
                rgb: &sdr,
                width: 80,
                height: 48,
            },
            Some(transfer) => IsoBase::Hdr {
                image: &hdr,
                source,
                transfer,
            },
        };
        for channels in [1, 3] {
            let gain_tile = |i| {
                let bytes = raster(Some(i), true, channels);
                if channels == 3 {
                    encode_lossless(&bytes, 80, 96).unwrap()
                } else {
                    encode_planar(
                        &PlanarImage {
                            width: 80,
                            height: 96,
                            format: Format::I400,
                            source_color: heif_pixels::ENCODE_COLOR,
                            bytes,
                        },
                        Lossless,
                    )
                    .unwrap()
                }
            };
            let gain_file = transformed(&gain_tile(0), &gain_tile(1), true);
            let gain = IsoGainInput {
                width: 80,
                height: 48,
                samples: &raster(None, true, channels),
                metadata: IsoGainMapMetadata {
                    base_hdr_headroom: if transfer.is_some() { 2. } else { 0. },
                    alternate_hdr_headroom: if transfer.is_some() { 0. } else { 2. },
                    use_base_colour_space: true,
                    channels: channels as u8,
                    gain_map_min: [0.; 3],
                    gain_map_max: [2.; 3],
                    gamma: [1.; 3],
                    base_offset: [0.; 3],
                    alternate_offset: [0.; 3],
                },
            };
            let mut options = IsoEncodeOptions {
                base: Lossless,
                ..Default::default()
            };
            if transfer.is_some() {
                options.alternate = heif_pixels::ENCODE_COLOR;
            }
            let file = encode_iso_gain_map(reference, gain, options).unwrap();
            let expected = decode_iso_hdr(&file).unwrap();
            let index = ImageIndex::parse(&file).unwrap();
            // Keep the validated ISO parameters, substituting independent
            // transformed grids for its decoded base and gain inputs.
            for threads in [1, 4] {
                let base = Base::new(Grid::parse(&base_file).unwrap(), threads);
                let mut item = iso_item(&index).unwrap();
                item.image = PrimaryImage::Grid(Grid::parse(&gain_file).unwrap());
                let actual = render_iso(
                    &index,
                    base,
                    super::Rendition::Direct(item),
                    IsoHdrOptions {
                        threads,
                        ..Default::default()
                    },
                )
                .unwrap();
                assert_eq!((actual.width, actual.height), (80, 48));
                assert_eq!(actual.headroom, expected.headroom);
                assert!(
                    actual.rgb16_le == expected.rgb16_le,
                    "{transfer:?} {channels} {threads}"
                );
            }
        }
    }
}

#[test]
fn chroma_phase_when_only_rotating_the_canvas() {
    struct Capture(usize, usize);
    impl Compose for Capture {
        fn size(&self) -> (usize, usize) {
            (self.0, self.1)
        }
        fn row(&self, _: usize, _: usize, src: &[u8], dst: &mut [u8], flip: bool) {
            for (i, pix) in dst.chunks_exact_mut(6).enumerate() {
                let start = if flip { src.len() - 3 * (i + 1) } else { i * 3 };
                pix[0..3].copy_from_slice(&src[start..start + 3]);
            }
        }
    }
    for (fmt, w, h) in [(Format::I422, 160, 96), (Format::I420, 159, 95)] {
        if cfg!(heif_av1) && fmt == Format::I420 {
            continue;
        }
        let tile = |offset: usize| {
            let count = crate::PlanarInfo::required_bytes(80, 96, fmt).unwrap();
            encode_planar(
                &PlanarImage {
                    width: 80,
                    height: 96,
                    format: fmt,
                    source_color: heif_pixels::ENCODE_COLOR,
                    bytes: (0..count)
                        .map(|i| (i * 67 + (i >> 5) * 7 + offset) as u8)
                        .collect(),
                },
                Lossless,
            )
            .unwrap()
        };
        let file = mux_grid_with_transforms(
            &[&tile(0), &tile(71)],
            heif_core::GridView {
                size: (w, h),
                canvas: &[Rotate(1)],
                tiles: &[],
            },
            None,
        )
        .unwrap();
        let rgb = crate::GridDecoder::new(&file, true)
            .unwrap()
            .decode_rgb_like_libheif()
            .unwrap();
        for threads in [1, 4] {
            let gain = gain_pixels::<3>(
                PrimaryImage::Grid(Grid::parse(&file).unwrap()),
                &[],
                0,
                threads,
                Luma::Mono,
            )
            .unwrap();
            assert!(gain.bytes == rgb.rgb);
            let hdr = Base::new(Grid::parse(&file).unwrap(), threads)
                .render(1., &Capture(h as usize, w as usize))
                .unwrap();
            assert!(
                hdr.rgb16_le
                    .chunks_exact(6)
                    .flat_map(|s| s[..3].iter().copied())
                    .eq(rgb.rgb.iter().copied())
            );
        }
    }
}
