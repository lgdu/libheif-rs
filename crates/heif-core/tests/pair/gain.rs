// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{picture, single};
use heif_core::{
    FileType, ImageIndex, IsoGainMapMetadata, ItemError, Nclx, PrimaryImage, PrimaryItem,
    SingleImage, mux_iso_gain_map, mux_iso_gain_map_grid, mux_iso_gain_map_grid_with_alpha,
    mux_iso_gain_map_with_alpha,
};

pub(super) const HDR: Nclx = Nclx {
    primaries: 9,
    transfer: 16,
    matrix: 9,
    full_range: false,
};
const SDR: Nclx = Nclx {
    primaries: 1,
    transfer: 13,
    matrix: 6,
    full_range: true,
};
pub(super) const ONE: IsoGainMapMetadata = IsoGainMapMetadata {
    base_hdr_headroom: 0.,
    alternate_hdr_headroom: 2.5,
    use_base_colour_space: true,
    channels: 1,
    gain_map_min: [-1. / 3.; 3],
    gain_map_max: [3.; 3],
    gamma: [1.; 3],
    base_offset: [1e-6; 3],
    alternate_offset: [-1. / 64.; 3],
};
pub(super) const THREE: IsoGainMapMetadata = IsoGainMapMetadata {
    channels: 3,
    use_base_colour_space: false,
    gain_map_min: [-1., -0.5, 0.],
    gain_map_max: [2., 2.1, 3.],
    gamma: [1., 1.2, 1.4],
    base_offset: [1. / 16., 0., -1. / 32.],
    ..ONE
};

#[test]
fn serialize_matches_iso_v0_fields_and_signed_numerators() {
    let mut bytes = vec![0, 0, 0, 0, 0, 0x40];
    for word in [0i32, 1, 5, 2, -1, 3, 3, 1, 1, 1, 1, 1000000, -1, 64] {
        bytes.extend(word.to_be_bytes());
    }
    assert_eq!(ONE.to_tmap().unwrap(), bytes);
    let p = THREE.to_tmap().unwrap();
    assert_eq!((p.len(), p[5]), (142, 128));
    assert_eq!(IsoGainMapMetadata::parse_tmap(&p).unwrap(), THREE);
    for value in [
        IsoGainMapMetadata {
            base_offset: [i32::MIN as f64; 3],
            ..ONE
        },
        IsoGainMapMetadata {
            alternate_offset: [i32::MAX as f64; 3],
            ..ONE
        },
        IsoGainMapMetadata {
            gamma: [1. / u32::MAX as f64; 3],
            ..ONE
        },
        IsoGainMapMetadata {
            gamma: [u32::MAX as f64; 3],
            ..ONE
        },
    ] {
        assert_eq!(
            IsoGainMapMetadata::parse_tmap(&value.to_tmap().unwrap()).unwrap(),
            value
        );
    }
}

#[test]
fn rejects_fields_that_would_be_lost_or_unrepresentable() {
    for bad in [
        IsoGainMapMetadata { channels: 0, ..ONE },
        IsoGainMapMetadata { channels: 2, ..ONE },
        IsoGainMapMetadata {
            channels: 1,
            ..THREE
        },
        IsoGainMapMetadata {
            gamma: [0.; 3],
            ..ONE
        },
        IsoGainMapMetadata {
            gamma: [-1.; 3],
            ..ONE
        },
        IsoGainMapMetadata {
            gamma: [1e-40; 3],
            ..ONE
        },
        IsoGainMapMetadata {
            base_offset: [1. + i32::MAX as f64; 3],
            ..ONE
        },
        IsoGainMapMetadata {
            alternate_offset: [f64::NAN; 3],
            ..ONE
        },
        IsoGainMapMetadata {
            gain_map_max: [-1.; 3],
            ..ONE
        },
        IsoGainMapMetadata {
            gain_map_min: [f64::INFINITY; 3],
            ..ONE
        },
        IsoGainMapMetadata {
            alternate_hdr_headroom: -0.1,
            ..ONE
        },
        IsoGainMapMetadata {
            base_hdr_headroom: 1. + u32::MAX as f64,
            ..ONE
        },
    ] {
        assert!(bad.to_tmap().is_err(), "{bad:?}");
    }
}

#[test]
fn one_tile_round_trip_preserves_both_hevc_payloads_and_clips_padding() {
    for (w, h) in [(64, 96), (65, 97)] {
        for chroma in [1, 3] {
            let base = single(false, chroma, w, h);
            let gain = single(false, 0, w, h);
            let result = mux_iso_gain_map(&base, &gain, &ONE, HDR).unwrap();
            let brands = FileType::parse(&result).unwrap();
            assert!(brands.compatible_brands().any(|b| b == *b"tmap"));
            let index = ImageIndex::parse(&result).unwrap();
            assert!(index.top_level_images().map(|it| it.id).eq([1]));
            let grid = index.grid().unwrap();
            assert_eq!(
                (grid.width, grid.height, grid.columns, grid.rows),
                (w, h, 1, 1)
            );
            let original = PrimaryItem::parse(&base).unwrap();
            let tile = &grid.tiles[0];
            assert_eq!(grid.color, Some(original.color.unwrap_or(SDR)));
            assert_eq!(tile.color, grid.color);
            assert_eq!(tile.hevc_config, original.hevc_config);
            assert_eq!(tile.data, original.data);
            assert!(!tile.has_transform);
            let map = index.iso_gain_map().unwrap().unwrap();
            assert_eq!(map.metadata, ONE);
            assert_eq!(map.alternate_color, Some(HDR));
            assert_eq!(map.tmap_id, 4);
            let plane = match map.image {
                PrimaryImage::Coded(image) => {
                    assert_eq!(map.id, 3);
                    image
                }
                PrimaryImage::Grid(mut g) => {
                    assert_eq!(map.id, 5);
                    assert_eq!((g.width, g.height), (w, h));
                    g.tiles.pop().unwrap()
                }
            };
            let original = PrimaryItem::parse(&gain).unwrap();
            assert_eq!(plane.data, original.data);
            assert_eq!(plane.hevc_config, original.hevc_config);
            assert!(!plane.has_transform);
        }
    }
}

#[test]
fn gain_dimensions_have_independent_bounds_for_av1_colour_only() {
    let size = (144, 132);
    for valid in [(18, 264), (288, 17), (23, 64), (22, 120)] {
        assert!(THREE.supports_dimensions(*b"av01", size, valid));
        assert!(!THREE.supports_dimensions(*b"hvc1", size, valid));
        assert!(!ONE.supports_dimensions(*b"av01", size, valid));
    }
    for invalid in [(0, 0), (17, 132), (144, 16), (144, 265), (289, 132)] {
        assert!(!THREE.supports_dimensions(*b"av01", size, invalid));
    }
    for codec in [*b"av01", *b"hvc1"] {
        assert!(THREE.supports_dimensions(codec, size, (60, 55)));
        assert!(ONE.supports_dimensions(codec, size, (36, 33)));
        assert!(!THREE.supports_dimensions(codec, (0, 1), (1, 1)));
        assert!(!THREE.supports_dimensions(codec, (1, 1), (u32::MAX, u32::MAX)));
    }
    assert!(!THREE.supports_dimensions(*b"jpeg", size, size));
}

#[test]
fn colour_gain_can_use_noninteger_scale_across_tile_boundaries() {
    let mut tiles: Vec<_> = (0..6).map(|_| picture(false, 1, 64, 96, 8, true)).collect();
    for (i, tile) in tiles.iter_mut().enumerate() {
        *tile.last_mut().unwrap() = i as u8;
    }
    let refs: Vec<_> = tiles.iter().map(Vec::as_slice).collect();
    let gain = single(false, 3, 128, 128);
    let result = mux_iso_gain_map_grid(&refs, (192, 192), &gain, &THREE, HDR).unwrap();
    let index = ImageIndex::parse(&result).unwrap();
    let grid = index.grid().unwrap();
    assert_eq!((grid.columns, grid.rows), (3, 2));
    for (i, tile) in grid.tiles.iter().enumerate() {
        assert_eq!(tile.data.last(), Some(&(i as u8)));
    }
    let m = index.iso_gain_map().unwrap().unwrap();
    assert_eq!(m.metadata, THREE);
    assert_eq!(m.alternate_color, Some(HDR));
    assert!(
        index
            .references()
            .filter(|r| r.from == m.tmap_id)
            .map(|r| r.to)
            .eq([1, 8])
    );
    assert_eq!(m.id, 8);
}

fn hdr10(transfer: u16) -> Vec<u8> {
    let mut config = [0; 23];
    config[0] = 1;
    config[16..19].copy_from_slice(&[0xfd, 0xfa, 0xfa]);
    config[21..23].copy_from_slice(&[15, 3]);
    SingleImage::Heic {
        config,
        parameters: [&[64, 1, 0], &[66, 1, 0], &[68, 1, 0]],
        nals: &[&[0x28, 1, 0]],
        padded_size: (128, 128),
    }
    .mux_hdr10(128, 128, transfer)
    .unwrap()
}

#[test]
fn reverse_hdr_preserves_both_transfer_functions() {
    for transfer in [16, 18] {
        let base = hdr10(transfer);
        let gain = single(false, 3, 64, 64);
        let m = IsoGainMapMetadata {
            base_hdr_headroom: 2.,
            alternate_hdr_headroom: 0.,
            ..THREE
        };
        let f = mux_iso_gain_map(&base, &gain, &m, SDR).unwrap();
        let index = ImageIndex::parse(&f).unwrap();
        let grid = index.grid().unwrap();
        assert_eq!(grid.color, Some(Nclx { transfer, ..HDR }));
        assert_eq!(grid.pixel_depths, Some([10; 3].as_slice()));
        let map = index.iso_gain_map().unwrap().unwrap();
        assert_eq!(map.metadata, m);
        assert_eq!(map.alternate_color, Some(SDR));
        assert!(mux_iso_gain_map(&base, &gain, &THREE, HDR).is_err());
        assert!(heif_core::mux_collection(&base, &base, 1).is_err());
    }
}

#[test]
fn rejects_incompatible_images_and_impossible_coverage() {
    let base = single(false, 1, 128, 128);
    let gain = single(false, 0, 64, 64);
    for bad in [
        single(true, 1, 128, 128),
        single(false, 0, 128, 128),
        single(false, 1, 127, 128),
        single(false, 1, 192, 192),
        picture(false, 1, 128, 128, 10, true),
        single(false, 1, 144, 144),
    ] {
        assert!(mux_iso_gain_map(&bad, &gain, &ONE, HDR).is_err());
    }
    for n in 0..gain.len() {
        assert!(mux_iso_gain_map(&base, &gain[..n], &ONE, HDR).is_err());
    }
    assert!(mux_iso_gain_map(&base, &gain, &THREE, HDR).is_err());
    assert!(
        mux_iso_gain_map(
            &base,
            &gain,
            &ONE,
            Nclx {
                primaries: 2,
                ..HDR
            }
        )
        .is_err()
    );
    assert!(mux_iso_gain_map_grid(&[&base, &base], (128, 128), &gain, &ONE, HDR).is_err());
    for size in [(65536, 1), (u32::MAX, u32::MAX), (16384, 16384)] {
        assert_eq!(
            mux_iso_gain_map_grid(&[&base], size, &gain, &ONE, HDR),
            Err(ItemError::Limit)
        );
    }
}

#[test]
fn repeated_configuration_fits_large_grid_and_unique_properties_are_bounded() {
    // 996 tiles leave four slots for base, gain, tone map and gain grid.
    let tile = single(false, 1, 64, 64);
    let files = vec![tile.as_slice(); 996];
    let gain = single(false, 0, 3983, 63);
    let result = mux_iso_gain_map_grid(&files, (15932, 252), &gain, &ONE, HDR).unwrap();
    let index = ImageIndex::parse(&result).unwrap();
    assert_eq!(index.grid().unwrap().tiles.len(), 996);
    assert_eq!(index.iso_gain_map().unwrap().unwrap().id, 1000);
    let many = vec![tile.as_slice(); 1000];
    assert_eq!(
        mux_iso_gain_map_grid(&many, (16000, 256), &gain, &ONE, HDR),
        Err(ItemError::Limit)
    );

    let pos = super::offset(&tile, b"hvcC") + 2;
    let mut distinct = vec![tile; 100];
    for (i, t) in distinct.iter_mut().enumerate() {
        t[pos] = i as u8;
    }
    let views: Vec<_> = distinct.iter().map(Vec::as_slice).collect();
    let gain = single(false, 0, 320, 320);
    assert_eq!(
        mux_iso_gain_map_grid(&views, (640, 640), &gain, &ONE, HDR),
        Err(ItemError::Limit)
    );
}

#[test]
fn preserve_millionths_and_dyadic_gain_extrema() {
    let mut m = THREE;
    m.gain_map_min = [-4.392683, -3.371083, -5.679702];
    m.gain_map_max = [3.940780, 3.390797, 3.391897];
    m.alternate_hdr_headroom = 2.300448;
    m.base_offset = [0.000001; 3];
    for v in [7.8788392543792725, 1.69043, 0.71582, 1. / 16_777_216.] {
        m.gamma[0] = v;
        let tmap = m.to_tmap().unwrap();
        let parsed = IsoGainMapMetadata::parse_tmap(&tmap).unwrap();
        assert_eq!(parsed, m);
        assert_eq!(parsed.to_tmap().unwrap(), tmap);
    }
}

#[test]
fn avif_single_preserves_coded_inputs_and_orders_renditions() {
    for (base_chroma, gain_chroma, metadata) in [(1, 0, ONE), (3, 3, THREE)] {
        let base = single(true, base_chroma, 99, 67);
        let gain = single(true, gain_chroma, 99, 67);
        let file = mux_iso_gain_map(&base, &gain, &metadata, HDR).unwrap();
        let brands = FileType::parse(&file).unwrap();
        assert_eq!(brands.major_brand, *b"avif");
        for brand in [*b"mif1", *b"avif", *b"tmap"] {
            assert!(brands.compatible_brands().any(|b| b == brand));
        }
        let index = ImageIndex::parse(&file).unwrap();
        assert!(index.top_level_images().map(|i| i.id).eq([1]));
        assert!(index.item(2).unwrap().hidden);
        assert!(!index.item(3).unwrap().hidden);
        assert!(
            index
                .references()
                .map(|e| (e.kind, e.from, e.to))
                .eq([(*b"dimg", 3, 1), (*b"dimg", 3, 2)])
        );
        // Group 4 lists the alternative before its primary fallback.
        let altr = super::offset(&file, b"altr");
        assert_eq!(
            &file[altr..altr + 20],
            [0u32, 4, 2, 3, 1].map(u32::to_be_bytes).concat()
        );
        let primary = index.primary().unwrap();
        assert_eq!(primary.kind, *b"av01");
        let grid = index.iso_primary_grid().unwrap();
        assert_eq!(
            (grid.width, grid.height, grid.columns, grid.rows),
            (99, 67, 1, 1)
        );
        assert_eq!(grid.tiles[0].id, primary.id);
        assert_eq!(grid.color, primary.color);
        let map = index.iso_gain_map().unwrap().unwrap();
        assert_eq!(map.metadata, metadata);
        assert_eq!(map.alternate_color, Some(HDR));
        let PrimaryImage::Coded(plane) = map.image else {
            panic!("expected av01");
        };
        for (coded, original) in [(&grid.tiles[0], &base), (&plane, &gain)] {
            let input = PrimaryItem::parse(original).unwrap();
            assert_eq!(coded.kind, *b"av01");
            assert_eq!(coded.color, Some(input.color.unwrap_or(SDR)));
            assert_eq!(coded.pixel_depths, input.pixel_depths);
            assert_eq!(coded.av1_config, input.av1_config);
            assert_eq!(coded.hevc_config, None);
            assert_eq!(coded.data, input.data);
            assert!(matches!(coded.data, std::borrow::Cow::Borrowed(_)));
        }
    }
}

#[test]
fn avif_explicit_grids_keep_row_order_and_clip_edges() {
    let tiles: Vec<_> = (0..4)
        .map(|i| {
            let mut tile = single(true, 1, 96, 96);
            *tile.last_mut().unwrap() = i;
            tile
        })
        .collect();
    let views: Vec<_> = tiles.iter().map(Vec::as_slice).collect();
    for (count, size, edge) in [(1, 96, 1), (4, 150, 2)] {
        let gain = single(true, 3, 64, 64);
        let b = mux_iso_gain_map_grid(&views[..count], (size, size), &gain, &THREE, HDR).unwrap();
        let index = ImageIndex::parse(&b).unwrap();
        assert_eq!(index.item(1).unwrap().kind, *b"grid");
        let grid = index.iso_primary_grid().unwrap();
        assert_eq!(
            (grid.width, grid.height, grid.columns, grid.rows),
            (size, size, edge, edge)
        );
        assert_eq!(grid.tiles.len(), count);
        for (i, tile) in grid.tiles.iter().enumerate() {
            assert_eq!(tile.data.last(), Some(&(i as u8)));
            assert_eq!(
                tile.av1_config,
                PrimaryItem::parse(&tiles[i]).unwrap().av1_config
            );
            assert!(index.item(tile.id).unwrap().hidden);
        }
        let map = index.iso_gain_map().unwrap().unwrap();
        assert_eq!((map.id, map.tmap_id), (count as u32 + 2, count as u32 + 3));
        assert_eq!(map.metadata, THREE);
    }
}

#[test]
fn avif_rejects_mixed_or_invalid_tone_map_inputs() {
    let base = single(true, 1, 64, 64);
    let gain = single(true, 0, 64, 64);
    let mut level = base.clone();
    level[super::offset(&base, b"av1C") + 1] ^= 1;
    for other in [
        level,
        single(false, 1, 64, 64),
        single(true, 3, 64, 64),
        single(true, 1, 63, 64),
        picture(true, 1, 64, 64, 10, true),
    ] {
        assert!(
            mux_iso_gain_map_grid(&[&base, &base, &base, &other], (128, 128), &gain, &ONE, HDR)
                .is_err()
        );
    }
    for n in [32, 65] {
        let tile = single(true, 1, n, n);
        let map = single(true, 0, n, n);
        assert!(
            mux_iso_gain_map_grid(&[tile.as_slice(); 4], (2 * n, 2 * n), &map, &ONE, HDR).is_err()
        );
    }
    for other in [
        single(false, 0, 64, 64),
        single(true, 1, 64, 64),
        picture(true, 0, 64, 64, 10, true),
    ] {
        assert!(mux_iso_gain_map(&base, &other, &ONE, HDR).is_err());
    }
    let file = mux_iso_gain_map_grid(&[base.as_slice(); 4], (128, 128), &gain, &ONE, HDR).unwrap();
    let mut mixed = file.clone();
    let av01 = super::offset(&file, b"av01");
    mixed[av01 - 4..av01].copy_from_slice(b"hvc1");
    let index = ImageIndex::parse(&mixed).unwrap();
    assert!(index.iso_primary_grid().is_err());
    assert!(index.iso_gain_map().is_err());
    let mut invalid = file.clone();
    invalid[super::offset(&file, b"av1C")] = 0;
    assert!(
        ImageIndex::parse(&invalid)
            .unwrap()
            .iso_primary_grid()
            .is_err()
    );
    for delay in [1, 0x10, 0x1f, 0x20] {
        let mut modified = file.clone();
        modified[super::offset(&file, b"av1C") + 3] = delay;
        let index = ImageIndex::parse(&modified).unwrap();
        assert_eq!(
            index.iso_primary_grid().is_ok(),
            matches!(delay, 0x10 | 0x1f)
        );
    }
    let mut missing = file.clone();
    let last = file.windows(4).rposition(|w| w == b"av1C").unwrap();
    missing[last..last + 4].copy_from_slice(b"hvcC");
    assert!(ImageIndex::parse(&missing).unwrap().iso_gain_map().is_err());
}

#[test]
fn single_as_grid_keeps_auxiliary_roles_and_moves_crop_to_canvas() {
    for av1 in [true, false] {
        let base = single(av1, 1, 65, 67);
        let alpha = single(av1, 0, 65, 67);
        let file = heif_core::mux_alpha(&base, &alpha, true).unwrap();
        let index = ImageIndex::parse(&file).unwrap();
        let grid = index.iso_primary_grid().unwrap();
        assert!(grid.has_auxiliary && grid.has_alpha);
        assert_eq!(grid.clean_aperture, index.primary().unwrap().clean_aperture);
        assert_eq!(grid.clean_aperture.is_some(), !av1);
        let tile = &grid.tiles[0];
        assert!(!tile.has_auxiliary && !tile.has_transform);
        assert_eq!(tile.clean_aperture, None);
    }
}

#[test]
fn avif_reverse_hdr_preserves_main10_cicp_for_direct_and_tiled_bases() {
    for transfer in [16, 18] {
        let base = SingleImage::Avif {
            config: [0x81, 2, 0x4c, 0],
            packet: b"av1 main10",
        }
        .mux_hdr10(96, 64, transfer)
        .unwrap();
        let original = PrimaryItem::parse(&base).unwrap();
        let cicp = Some(Nclx { transfer, ..HDR });
        assert_eq!(original.color, cicp);
        assert_eq!(original.pixel_depths, Some([10; 3].as_slice()));
        assert!(heif_core::mux_collection(&base, &base, 1).is_err());
        for (chroma, params) in [(0, ONE), (3, THREE)] {
            let gain = single(true, chroma, 48, 32);
            let reverse = IsoGainMapMetadata {
                base_hdr_headroom: 2.,
                alternate_hdr_headroom: 0.,
                ..params
            };
            let direct = mux_iso_gain_map(&base, &gain, &reverse, SDR).unwrap();
            let tiled =
                mux_iso_gain_map_grid(&[base.as_slice(); 4], (192, 128), &gain, &reverse, SDR)
                    .unwrap();
            for (file, count) in [(direct, 1), (tiled, 4)] {
                let index = ImageIndex::parse(&file).unwrap();
                let grid = index.iso_primary_grid().unwrap();
                assert_eq!(grid.color, cicp);
                assert_eq!(grid.pixel_depths, original.pixel_depths);
                assert_eq!(grid.tiles.len(), count);
                for tile in grid.tiles {
                    assert_eq!(tile.color, cicp);
                    assert_eq!(tile.pixel_depths, original.pixel_depths);
                    assert_eq!(tile.av1_config, original.av1_config);
                    assert_eq!(tile.data, original.data);
                }
                let map = index.iso_gain_map().unwrap().unwrap();
                assert_eq!(map.metadata, reverse);
                assert_eq!(map.alternate_color, Some(SDR));
            }
            assert!(mux_iso_gain_map(&base, &gain, &params, HDR).is_err());
            let planar = picture(true, 1, 96, 64, 10, true);
            assert!(mux_iso_gain_map(&planar, &gain, &reverse, SDR).is_err());
            let sdr = single(true, 1, 96, 64);
            assert!(mux_iso_gain_map(&sdr, &gain, &reverse, SDR).is_err());
            let mut full = base.clone();
            full[super::offset(&base, b"colr") + 10] = 0x80;
            assert!(mux_iso_gain_map(&full, &gain, &reverse, SDR).is_err());
        }
    }
}

#[test]
fn avif_hdr10_requires_matching_config_and_transfer() {
    for (config, transfer) in [
        ([0x81, 0, 0x4c, 0], 13),
        ([0x81, 0, 0x0c, 0], 16),
        ([0x81, 0x20, 0x42, 0], 16),
        ([0x81, 0, 0x5c, 0], 18),
        ([0x81, 0x40, 0x6c, 0], 18),
        ([0x81, 0x20, 0x4c, 0], 18),
        ([0x01, 0, 0x4c, 0], 16),
    ] {
        assert!(
            SingleImage::Avif {
                config,
                packet: b"av1"
            }
            .mux_hdr10(96, 64, transfer)
            .is_err()
        );
    }
}

#[test]
fn tmap_alpha_is_hidden_and_independent_of_gain_depth_and_padding() {
    for av1 in [false, true] {
        let urn: &[u8] = if av1 {
            b"urn:mpeg:mpegB:cicp:systems:auxiliary:alpha"
        } else {
            b"urn:mpeg:hevc:2015:auxid:1"
        };
        for (w, h) in [(128, 64), (127, 63)] {
            let base = single(av1, 1, w, h);
            let gain = single(av1, 0, w, h);
            let tile = single(av1, 1, 64, 64);
            let padded = !av1 && w == 127;
            for depth in [8, 10, 12] {
                let mut alpha = picture(av1, 0, w, h, depth, true);
                *alpha.last_mut().unwrap() = 0x55;
                let source = PrimaryItem::parse(&alpha).unwrap();
                for prem in [true, false] {
                    let files = [
                        mux_iso_gain_map_with_alpha(&base, &gain, &alpha, prem, &ONE, HDR).unwrap(),
                        mux_iso_gain_map_grid_with_alpha(
                            &[&tile, &tile],
                            (w, h),
                            &gain,
                            &alpha,
                            prem,
                            &ONE,
                            HDR,
                        )
                        .unwrap(),
                    ];
                    for (n, file) in (1..).zip(files) {
                        let index = ImageIndex::parse(&file).unwrap();
                        assert!(index.top_level_images().map(|i| i.id).eq([1]));
                        let primary = index.iso_primary_grid().unwrap();
                        assert!(primary.has_alpha);
                        assert_eq!(
                            (primary.width, primary.height, primary.tiles.len()),
                            (w, h, n)
                        );
                        let id = index.alpha_image_id(1).unwrap().unwrap();
                        assert!(index.auxiliary_images(1).eq([id]));
                        assert_eq!(index.auxiliary_type(id).unwrap(), urn);
                        let info = index.item(id).unwrap();
                        assert!(info.hidden && info.is_auxiliary);
                        assert_eq!(info.kind == *b"grid", padded);
                        let mask = if av1 {
                            index.avif_alpha_grid()
                        } else {
                            index.heic_alpha_grid()
                        }
                        .unwrap()
                        .unwrap();
                        assert_eq!((mask.width, mask.height, mask.tiles.len()), (w, h, 1));
                        assert_eq!(mask.color, None);
                        assert_eq!(mask.pixel_depths, Some([depth].as_slice()));
                        let coded = &mask.tiles[0];
                        assert_eq!(coded.color, None);
                        assert_eq!(coded.data, source.data);
                        assert_eq!(coded.hevc_config, source.hevc_config);
                        assert_eq!(coded.av1_config, source.av1_config);
                        assert!(index.item(coded.id).unwrap().hidden);
                        assert_eq!(coded.auxiliary_type, (!padded).then_some(urn));
                        assert!(!coded.has_transform);
                        assert!(
                            index
                                .references()
                                .filter(|r| &r.kind == b"prem")
                                .map(|r| (r.from, r.to))
                                .eq(prem.then_some((1, id)))
                        );
                        let map = index.iso_gain_map().unwrap().unwrap();
                        assert_eq!((map.metadata, map.alternate_color), (ONE, Some(HDR)));
                        assert!(index.item(map.id).unwrap().hidden);
                        assert_ne!(id, map.id);
                        assert!(
                            index
                                .references()
                                .filter(|r| r.from == map.tmap_id)
                                .map(|r| r.to)
                                .eq([1, map.id])
                        );
                        if av1 {
                            let offset = super::offset(&file, b"altr");
                            assert_eq!(
                                &file[offset..offset + 20],
                                [0, index.items().len() as u32 + 1, 2, map.tmap_id, 1]
                                    .map(u32::to_be_bytes)
                                    .concat()
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn tmap_rejects_mixed_codecs_wrong_alpha_size_and_nested_inputs() {
    for av1 in [true, false] {
        let base = single(av1, 1, 128, 128);
        let gain = single(av1, 0, 64, 64);
        let alpha = picture(av1, 0, 128, 128, 12, true);
        let mux = |a: &[u8]| mux_iso_gain_map_with_alpha(&base, &gain, a, true, &ONE, HDR);
        for bad in [
            single(!av1, 0, 128, 128),
            single(av1, 1, 128, 128),
            single(av1, 0, 127, 128),
            single(av1, 0, 128, 127),
            heif_core::mux_alpha(&base, &alpha, true).unwrap(),
            mux(&alpha).unwrap(),
        ] {
            assert!(mux(&bad).is_err());
        }
        for n in 0..alpha.len() {
            assert!(mux(&alpha[..n]).is_err());
        }
        let tile = single(av1, 1, 64, 64);
        assert!(
            mux_iso_gain_map_grid_with_alpha(
                &[tile.as_slice(); 4],
                (128, 128),
                &gain,
                &gain,
                false,
                &ONE,
                HDR
            )
            .is_err()
        );
    }
}

#[test]
fn alpha_counts_towards_the_tmap_item_limit() {
    // 249 by 4 tiles, base grid, gain, tmap and one direct alpha.
    let tile = single(false, 1, 64, 64);
    let tiles = vec![tile.as_slice(); 996];
    let size = (15936, 256);
    let gain = single(false, 0, 3984, 64);
    let mask = picture(false, 0, size.0, size.1, 10, true);
    let file =
        mux_iso_gain_map_grid_with_alpha(&tiles, size, &gain, &mask, true, &ONE, HDR).unwrap();
    let index = ImageIndex::parse(&file).unwrap();
    assert_eq!(index.items().len(), 1000);
    assert_eq!(index.alpha_image_id(1).unwrap(), Some(1000));

    // Clipping the padded gain adds a separate descriptor. An odd canvas
    // also needs a descriptor for alpha.
    for (size, (gw, gh)) in [((15932, 252), (3983, 63)), ((15935, 255), (15935, 255))] {
        let gain = single(false, 0, gw, gh);
        let alpha = single(false, 0, size.0, size.1);
        assert_eq!(
            mux_iso_gain_map_grid_with_alpha(&tiles, size, &gain, &alpha, true, &ONE, HDR),
            Err(ItemError::Limit)
        );
    }
}

#[test]
fn transformed_iso_view_checks_gain_scale_and_alpha_against_final_dimensions() {
    use heif_core::{
        GridTransform::{Crop, Rotate},
        GridView, mux_iso_gain_map_grid_with_transforms,
    };
    for av1 in [false, true] {
        let tile = single(av1, 3, 96, 96);
        let view = GridView {
            size: (160, 96),
            canvas: &[
                Rotate(1),
                Crop {
                    left: 6,
                    top: 10,
                    width: 80,
                    height: 120,
                },
            ],
            tiles: &[&[Rotate(1)], &[Rotate(3)]],
        };
        let map = single(av1, 0, 40, 60);
        let mask = picture(av1, 0, 80, 120, 12, true);
        let write = |gain: &[u8], alpha: &[u8]| {
            mux_iso_gain_map_grid_with_transforms(
                &[&tile, &tile],
                view,
                gain,
                Some((alpha, false)),
                &ONE,
                HDR,
            )
        };
        assert!(write(&map, &single(av1, 0, 160, 96)).is_err());
        assert!(write(&single(av1, 0, 80, 48), &mask).is_err());
        let file = write(&map, &mask).unwrap();
        let index = ImageIndex::parse(&file).unwrap();
        let grid = index.iso_primary_grid().unwrap();
        assert_eq!((grid.width, grid.height), (160, 96));
        assert_eq!(grid.display_dimensions().unwrap(), (80, 120));
        let variant = index.iso_gain_map().unwrap().unwrap();
        assert_eq!(variant.metadata, ONE);
        assert_eq!(variant.alternate_color, Some(HDR));
        let alpha = if av1 {
            index.avif_alpha_grid()
        } else {
            index.heic_alpha_grid()
        }
        .unwrap()
        .unwrap();
        assert_eq!(alpha.display_dimensions().unwrap(), (80, 120));
    }
}

#[test]
fn nested_gain_and_alpha_follow_the_root_display_in_both_graph_orders() {
    use heif_core::{
        DerivedItem::{Coded, Grid, Identity},
        GridTransform::{Crop, Rotate},
        mux_derived_with_auxiliaries,
    };
    let ops = [
        Crop {
            left: 1,
            top: 2,
            width: 185,
            height: 61,
        },
        Rotate(3),
    ];
    for av1 in [false, true] {
        let tile = single(av1, 3, 96, 64);
        let alpha = picture(av1, 0, 61, 185, 12, true);
        for graph in [
            [
                Identity {
                    input: 2,
                    transforms: &ops,
                },
                Grid {
                    size: (192, 64),
                    inputs: &[3, 3],
                    transforms: &[],
                },
                Coded(&tile),
            ],
            [
                Grid {
                    size: (192, 64),
                    inputs: &[2, 2],
                    transforms: &ops,
                },
                Identity {
                    input: 3,
                    transforms: &[],
                },
                Coded(&tile),
            ],
        ] {
            for (chroma, metadata) in [(0, &ONE), (3, &THREE)] {
                let gain = single(av1, chroma, 61, 185);
                for mask in [
                    None,
                    Some((alpha.as_slice(), false)),
                    Some((alpha.as_slice(), true)),
                ] {
                    let file =
                        mux_derived_with_auxiliaries(&graph, mask, Some((&gain, metadata, HDR)))
                            .unwrap();
                    let index = ImageIndex::parse(&file).unwrap();
                    assert_eq!(index.primary_id(), 1);
                    assert_eq!(
                        index.resolve(3).unwrap().data,
                        PrimaryItem::parse(&tile).unwrap().data
                    );
                    assert_eq!(
                        index.resolve(4).unwrap().data,
                        PrimaryItem::parse(&gain).unwrap().data
                    );
                    assert_eq!(index.item(5).unwrap().kind, *b"tmap");
                    assert_eq!(index.item(5).unwrap().hidden, !av1);
                    let gain_id = if av1 { 4 } else { 6 };
                    let (base, coverage, associated) = index.derived_primary_with_alpha().unwrap();
                    assert_eq!(base.root().display_size, (61, 185));
                    assert_eq!(base.nodes().len(), 3);
                    assert_eq!(coverage.is_some(), mask.is_some());
                    assert_eq!(associated, mask.is_some_and(|(_, prem)| prem));
                    if let Some(plane) = coverage {
                        assert_eq!(plane.display_dimensions().unwrap(), (61, 185));
                        assert_eq!(plane.tiles.len(), 1);
                        assert_eq!(plane.tiles[0].pixel_depths, Some([12].as_slice()));
                        assert_eq!(
                            plane.tiles[0].data,
                            PrimaryItem::parse(&alpha).unwrap().data
                        );
                    }
                    let map = index.iso_gain_map().unwrap().unwrap();
                    assert_eq!((map.tmap_id, map.id), (5, gain_id));
                    assert_eq!(map.metadata, *metadata);
                    assert_eq!(map.alternate_color, Some(HDR));
                    let texture = match map.image {
                        PrimaryImage::Coded(item) => {
                            assert!(av1);
                            item
                        }
                        PrimaryImage::Grid(mut grid) => {
                            assert!(!av1);
                            assert_eq!(grid.display_dimensions().unwrap(), (61, 185));
                            assert_eq!(grid.tiles.len(), 1);
                            grid.tiles.pop().unwrap()
                        }
                    };
                    assert_eq!(texture.data, PrimaryItem::parse(&gain).unwrap().data);
                    assert!(
                        index
                            .references()
                            .filter(|r| r.from == 5 && r.kind == *b"dimg")
                            .map(|r| r.to)
                            .eq([1, gain_id])
                    );
                    if !av1 {
                        assert!(
                            index
                                .references()
                                .any(|r| r.from == 6 && r.to == 4 && r.kind == *b"dimg")
                        );
                    }
                    let alpha_id = if av1 { 6 } else { 8 };
                    assert_eq!(index.alpha_image_id(1).unwrap(), mask.map(|_| alpha_id));
                    if let Some((_, prem)) = mask {
                        let coded = if av1 { 6 } else { 7 };
                        assert_eq!(
                            index.resolve(coded).unwrap().data,
                            PrimaryItem::parse(&alpha).unwrap().data
                        );
                        assert_eq!(
                            index
                                .references()
                                .any(|r| r.from == 1 && r.to == alpha_id && r.kind == *b"prem"),
                            prem
                        );
                    }
                }
                let wrong = single(av1, chroma, 185, 61);
                assert!(
                    mux_derived_with_auxiliaries(&graph, None, Some((&wrong, metadata, HDR)))
                        .is_err()
                );
            }
        }
    }
}

#[test]
fn direct_and_derived_rgb10_gain_require_a_data_profile() {
    use heif_core::{
        DerivedItem::{Coded, Identity},
        mux_derived_with_graphs,
    };
    let base = single(false, 3, 128, 128);
    let mux = |gain: &[u8]| {
        mux_derived_with_graphs(
            &[Coded(&base)],
            None,
            Some((
                &[
                    Identity {
                        input: 2,
                        transforms: &[],
                    },
                    Coded(gain),
                ],
                &THREE,
                HDR,
            )),
        )
    };
    let texture = picture(false, 1, 128, 128, 10, true);
    assert!(mux_iso_gain_map(&base, &texture, &THREE, HDR).is_ok());
    assert!(mux(&texture).is_ok());
    for transfer in [16, 18] {
        let hdr = hdr10(transfer);
        assert!(mux_iso_gain_map(&base, &hdr, &THREE, HDR).is_err());
        assert!(mux(&hdr).is_err());
    }
}

#[test]
fn nested_reverse_mapping_requires_a_signalled_hdr_base() {
    use heif_core::{
        DerivedItem::{Coded, Identity},
        mux_derived_with_auxiliaries,
    };
    let metadata = IsoGainMapMetadata {
        base_hdr_headroom: 2.,
        alternate_hdr_headroom: 0.,
        ..THREE
    };
    let gain = single(false, 3, 64, 64);
    let mux = |base: &[u8]| {
        mux_derived_with_auxiliaries(
            &[
                Identity {
                    input: 2,
                    transforms: &[],
                },
                Coded(base),
            ],
            None,
            Some((&gain, &metadata, SDR)),
        )
    };
    for transfer in [16, 18] {
        let file = mux(&hdr10(transfer)).unwrap();
        let index = ImageIndex::parse(&file).unwrap();
        assert_eq!(
            index.resolve(2).unwrap().color,
            Some(Nclx { transfer, ..HDR })
        );
        let map = index.iso_gain_map().unwrap().unwrap();
        assert_eq!(map.metadata, metadata);
        assert_eq!(map.alternate_color, Some(SDR));
        assert_eq!((map.id, map.tmap_id), (3, 4));
    }
    assert!(mux(&picture(false, 1, 128, 128, 10, true)).is_err());
}

#[test]
fn nested_gain_validates_the_base_leaf_and_ordered_tone_map_inputs() {
    use heif_core::{
        DerivedItem::{Coded, Grid, Identity},
        mux_derived_with_auxiliaries,
    };
    let base = single(true, 1, 96, 64);
    let gain = single(true, 0, 48, 32);
    let mask = single(true, 0, 96, 64);
    let file = mux_derived_with_auxiliaries(
        &[
            Grid {
                size: (96, 64),
                inputs: &[2],
                transforms: &[],
            },
            Identity {
                input: 3,
                transforms: &[],
            },
            Coded(&base),
        ],
        Some((&mask, true)),
        Some((&gain, &ONE, HDR)),
    )
    .unwrap();
    let parse = |data: &[u8]| {
        ImageIndex::parse(data)?
            .iso_gain_map()
            .map(|item| item.map(|g| g.id))
    };
    assert_eq!(parse(&file).unwrap(), Some(4));
    let replace = |pattern: &[u8], bytes: &[u8]| {
        let mut bad = file.clone();
        let start = file
            .windows(pattern.len())
            .position(|p| p == pattern)
            .unwrap();
        bad[start..start + bytes.len()].copy_from_slice(bytes);
        assert!(parse(&bad).is_err());
    };
    // The visible grid has no codec property. Its coded grandchild still
    // needs to match the gain map, and a cyclic base must fail as well.
    replace(b"\0\x03\0\0av01", b"\0\x03\0\0hvc1");
    replace(b"dimg\0\x02\0\x01\0\x03", b"dimg\0\x02\0\x01\0\x01");
    let dimg = b"dimg\0\x05\0\x02\0\x01\0\x04";
    replace(dimg, b"dimg\0\x05\0\x02\0\x04\0\x01");
    replace(dimg, b"dimg\0\x05\0\x02\0\x01\0\x01");
}
