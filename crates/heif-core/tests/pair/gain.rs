// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{picture, single};
use heif_core::{
    FileType, ImageIndex, IsoGainMapMetadata, ItemError, Nclx, PrimaryImage, PrimaryItem,
    SingleImage, mux_iso_gain_map, mux_iso_gain_map_grid,
};

const HDR: Nclx = Nclx {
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
const ONE: IsoGainMapMetadata = IsoGainMapMetadata {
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
const THREE: IsoGainMapMetadata = IsoGainMapMetadata {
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
