// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{picture, single};
use heif_core::{FileType, ImageIndex, ItemError, PrimaryItem, mux_grid, mux_grid_with_alpha};

#[test]
fn opaque_grids_preserve_packet_order_and_format() {
    for av1 in [false, true] {
        for chroma in 0..=3 {
            for depth in [8, 10, 12] {
                let mut tiles = vec![picture(av1, chroma, 96, 64, depth, true); 6];
                for (i, tile) in tiles.iter_mut().enumerate() {
                    *tile.last_mut().unwrap() = i as u8;
                }
                let views: Vec<_> = tiles.iter().map(Vec::as_slice).collect();
                let size = if av1 && matches!(chroma, 1 | 2) {
                    (210, 78)
                } else {
                    (211, 79)
                };
                let file = mux_grid(&views, size).unwrap();
                let brands = FileType::parse(&file).unwrap();
                assert!(brands.compatible_brands().all(|b| b != *b"tmap"));
                let index = ImageIndex::parse(&file).unwrap();
                assert!(index.top_level_images().map(|i| i.id).eq([1]));
                assert!(index.items()[1..].iter().all(|i| i.hidden));
                assert!(index.iso_gain_map().unwrap().is_none());
                let grid = index.grid().unwrap();
                assert_eq!(
                    (grid.width, grid.height, grid.columns, grid.rows),
                    (size.0, size.1, 3, 2)
                );
                assert!(!grid.has_alpha);
                assert_eq!(grid.tiles.len(), views.len());
                for (tile, view) in grid.tiles.iter().zip(views) {
                    let src = PrimaryItem::parse(view).unwrap();
                    assert_eq!(tile.kind, src.kind);
                    assert_eq!(tile.data, src.data);
                    assert_eq!(tile.color, src.color);
                    assert_eq!(tile.hevc_config, src.hevc_config);
                    assert_eq!(tile.av1_config, src.av1_config);
                    assert_eq!(tile.pixel_depths, src.pixel_depths);
                }
            }
        }
    }
}

#[test]
fn alpha_grids_use_one_reverse_association_and_independent_depth() {
    for av1 in [false, true] {
        for prem in [false, true] {
            for depth in [8, 10, 12] {
                let tile = single(av1, 3, 64, 96);
                let mask = picture(av1, 0, 64, 96, depth, true);
                let file = mux_grid_with_alpha(
                    &[tile.as_slice(); 4],
                    (125, 127),
                    &[mask.as_slice(); 4],
                    prem,
                )
                .unwrap();
                let index = ImageIndex::parse(&file).unwrap();
                assert_eq!(index.items().len(), 10);
                assert!(index.items()[1..].iter().all(|i| i.hidden));
                assert_eq!(index.alpha_image_id(1).unwrap(), Some(6));
                assert!(index.grid().unwrap().has_alpha);
                let alpha = if av1 {
                    index.avif_alpha_grid()
                } else {
                    index.heic_alpha_grid()
                }
                .unwrap()
                .unwrap();
                assert_eq!(
                    (alpha.width, alpha.height, alpha.columns, alpha.rows),
                    (125, 127, 2, 2)
                );
                assert_eq!(alpha.pixel_depths, Some(&[depth][..]));
                assert!(alpha.tiles.iter().map(|i| i.id).eq([7, 8, 9, 10]));
                assert!(
                    index
                        .references()
                        .filter(|r| &r.kind == b"auxl")
                        .map(|r| (r.from, r.to))
                        .eq([(6, 1)])
                );
                assert!(
                    index
                        .references()
                        .filter(|r| &r.kind == b"prem")
                        .map(|r| (r.from, r.to))
                        .eq(prem.then_some((1, 6)))
                );
            }
        }
    }
}

#[test]
fn clean_apertures_can_only_be_removed_where_cropped_by_canvas() {
    let plain = single(false, 1, 66, 64);
    let padded = single(false, 1, 65, 63);
    let file = mux_grid(&[&plain, &padded], (131, 63)).unwrap();
    let grid = ImageIndex::parse(&file).unwrap().grid().unwrap();
    assert!(
        grid.tiles
            .iter()
            .all(|t| t.clean_aperture.is_none() && (t.width, t.height) == (66, 64))
    );
    assert!(mux_grid(&[&padded, &plain], (131, 63)).is_err());
    assert!(mux_grid(&[&plain, &padded], (132, 63)).is_err());
    assert!(mux_grid(&[&plain, &padded], (131, 64)).is_err());
}

#[test]
fn reject_inconsistent_sampling_coverage_and_dependent_tiles() {
    for av1 in [false, true] {
        let tile = single(av1, 1, 64, 64);
        let mask = single(av1, 0, 64, 64);
        let nested = mux_grid(&[&tile], (64, 64)).unwrap();
        let size = (128, 64);
        assert!(mux_grid(&[], size).is_err());
        assert!(mux_grid(&[&tile], size).is_err());
        assert!(mux_grid(&[tile.as_slice(); 3], size).is_err());
        assert!(mux_grid(&[&tile], (64, 0)).is_err());
        assert!(mux_grid(&[&tile], (u32::MAX, 1)).is_err());
        for bad in [
            single(!av1, 1, 64, 64),
            single(av1, 3, 64, 64),
            single(av1, 1, 66, 64),
            picture(av1, 1, 64, 64, 10, true),
            picture(av1, 1, 64, 64, 8, true),
            nested,
        ] {
            assert!(mux_grid(&[&tile, &bad], size).is_err());
        }
        assert!(mux_grid_with_alpha(&[tile.as_slice(); 2], size, &[], false).is_err());
        for bad in [
            single(!av1, 0, 64, 64),
            tile.clone(),
            single(av1, 0, 66, 64),
            picture(av1, 0, 64, 64, 12, true),
        ] {
            assert!(
                mux_grid_with_alpha(&[tile.as_slice(); 2], size, &[&mask, &bad], true).is_err()
            );
        }
    }
    let small = single(true, 1, 48, 64);
    assert!(mux_grid(&[small.as_slice(); 2], (96, 64)).is_err());
}

#[test]
fn counts_grid_items_and_limits_each_axis() {
    let tile = single(false, 1, 64, 64);
    let mask = single(false, 0, 64, 64);
    let file = mux_grid(&[tile.as_slice(); 999], (111 * 64, 9 * 64)).unwrap();
    let index = ImageIndex::parse(&file).unwrap();
    assert_eq!(index.items().len(), 1000);
    assert_eq!(index.grid().unwrap().tiles.len(), 999);
    assert_eq!(
        mux_grid(&[tile.as_slice(); 1000], (250 * 64, 4 * 64)),
        Err(ItemError::Limit)
    );
    assert_eq!(
        mux_grid_with_alpha(
            &[tile.as_slice(); 500],
            (250 * 64, 2 * 64),
            &[mask.as_slice(); 500],
            false
        ),
        Err(ItemError::Limit)
    );
    for size in [(64 * 257, 64), (64, 64 * 257)] {
        assert!(mux_grid(&[tile.as_slice(); 257], size).is_err());
    }
}

#[test]
fn avif_canvas_matches_chroma_axes_even_at_partial_edges() {
    let i420 = single(true, 1, 64, 64);
    let i422 = picture(true, 2, 64, 64, 8, true);
    let i444 = single(true, 3, 64, 64);
    for size in [(127, 64), (128, 63)] {
        assert!(mux_grid(&[&i420, &i420], size).is_err());
        assert_eq!(mux_grid(&[&i422, &i422], size).is_ok(), size.0 == 128);
        assert!(mux_grid(&[&i444, &i444], size).is_ok());
    }
    let small = single(true, 3, 32, 64);
    assert!(mux_grid(&[&small], (32, 64)).is_err());
}

#[test]
fn ordered_views_reject_invalid_apertures_and_mixed_sampling() {
    use heif_core::{
        GridTransform::{CleanAperture, Crop, Mirror, Rotate},
        GridView, mux_grid_with_transforms,
    };
    for av1 in [false, true] {
        let tile = picture(av1, 1, 96, 96, 10, true);
        let write = |canvas: &[_], tiles: &[&[_]]| {
            mux_grid_with_transforms(
                &[&tile, &tile],
                GridView {
                    size: (160, 80),
                    canvas,
                    tiles,
                },
                None,
            )
        };
        let crop = |left, width| Crop {
            left,
            top: 0,
            width,
            height: 80,
        };
        let a = crop(0, 80);
        let b = crop(1, 80);
        for ops in [
            &[Rotate(4)][..],
            &[Mirror(2)],
            &[Rotate(1), Rotate(3)],
            &[Mirror(0), Mirror(1)],
            &[a, b],
            &[CleanAperture([0; 32])],
            &[crop(0, 0)],
            &[crop(u32::MAX, 1)],
            &[crop(0, u32::MAX)],
            &[Rotate(1), crop(0, 81)],
        ] {
            assert!(write(ops, &[]).is_err(), "{ops:?}");
        }
        assert!(write(&[], &[&[a]]).is_err());
        assert!(write(&[], &[&[a], &[]]).is_err());
        assert!(write(&[], &[&[a], &[b]]).is_err()); // 420 and 444
        assert!(write(&[], &[&[crop(0, 72)][..]; 2]).is_err()); // no longer covers canvas
        let file = write(
            &[Rotate(1), crop(1, 76), Mirror(0)],
            &[&[b], &[b, Mirror(1)]],
        )
        .unwrap();
        let grid = heif_core::Grid::parse(&file).unwrap();
        assert_eq!(grid.display_dimensions().unwrap(), (76, 80));
        assert_eq!(grid.tile_dimensions().unwrap(), (80, 80));
        assert_eq!(grid.crop_index, 1);
        assert_eq!(grid.tile_crop_index(1), 0);
        assert_eq!(grid.tiles[0].data, PrimaryItem::parse(&tile).unwrap().data);
        assert_eq!(
            write(&[], &[&[], &[]]).unwrap(),
            mux_grid(&[&tile, &tile], (160, 80)).unwrap()
        );
    }
}

#[test]
fn transformed_positions_require_uncropped_packets_and_original_grid_coverage() {
    use heif_core::{
        GridTransform::{Mirror, Rotate},
        GridView, mux_grid_with_transforms,
    };
    let tile = single(false, 1, 96, 64);
    let mut view = GridView {
        size: (190, 64),
        canvas: &[],
        tiles: &[&[Rotate(1)][..]; 2],
    };
    assert!(mux_grid_with_transforms(&[&tile, &tile], view, None).is_err());
    let padded = single(false, 1, 95, 63);
    view.size = (191, 63);
    view.tiles = &[&[], &[Mirror(1)]];
    assert!(mux_grid_with_transforms(&[&tile, &padded], view, None).is_err());
    view.tiles = &[&[Mirror(1)], &[]];
    assert!(mux_grid_with_transforms(&[&tile, &padded], view, None).is_ok());
}

#[test]
fn repeated_transform_properties_are_interned_across_both_planes() {
    use heif_core::{
        GridTransform::{Crop, Mirror, Rotate},
        GridView, mux_grid_with_transforms,
    };
    let tile = single(true, 3, 96, 96);
    let mask = picture(true, 0, 96, 96, 12, true);
    let ops = [
        Mirror(0),
        Crop {
            left: 2,
            top: 4,
            width: 94,
            height: 92,
        },
        Rotate(2),
    ];
    let view = GridView {
        size: (94 * 12, 92 * 10),
        canvas: &[],
        tiles: &[ops.as_slice(); 120],
    };
    let file = mux_grid_with_transforms(
        &[tile.as_slice(); 120],
        view,
        Some((&[mask.as_slice(); 120], true)),
    )
    .unwrap();
    let index = ImageIndex::parse(&file).unwrap();
    let color = index.grid().unwrap();
    let alpha = index.avif_alpha_grid().unwrap().unwrap();
    for grid in [color, alpha] {
        assert_eq!(grid.tiles.len(), 120);
        assert_eq!(grid.tile_dimensions().unwrap(), (94, 92));
        assert_eq!(grid.tile_crop_index(119), 1);
    }
}

#[test]
fn strict_avif_grid_preflight_preserves_the_native_reader() {
    for chroma in 0..=3 {
        for depth in [8, 10, 12] {
            let tile = picture(true, chroma, 64, 64, depth, true);
            for mask_depth in [8, 10, 12] {
                let mask = picture(true, 0, 64, 64, mask_depth, true);
                let mut file = mux_grid_with_alpha(
                    &[tile.as_slice(); 4],
                    (66, 66),
                    &[mask.as_slice(); 4],
                    false,
                )
                .unwrap();
                let index = ImageIndex::parse(&file).unwrap();
                assert_eq!(index.preflight_avif_grid().is_ok(), depth == mask_depth);
                assert!(index.avif_alpha_grid().unwrap().is_some());
                assert_eq!(index.grid().unwrap().tiles.len(), 4);
                let end = u32::from_be_bytes(file[..4].try_into().unwrap()) as usize;
                for brand in file[8..end].chunks_exact_mut(4) {
                    if brand == b"avif" {
                        brand.copy_from_slice(b"mif1");
                    }
                }
                let index = ImageIndex::parse(&file).unwrap();
                assert!(matches!(
                    index.preflight_avif_grid(),
                    Err(ItemError::Unsupported("AVIF still brand"))
                ));
                assert_eq!(index.grid().unwrap().width, 66);
            }
        }
    }
}

#[test]
fn strict_avif_grid_checks_the_stored_format_and_coverage() {
    let tile = single(true, 1, 64, 64);
    let file = mux_grid(&[tile.as_slice(); 4], (66, 66)).unwrap();
    assert!(
        ImageIndex::parse(&file)
            .unwrap()
            .preflight_avif_grid()
            .is_ok()
    );
    let mut wrong = file.clone();
    let pos = wrong.windows(4).position(|s| s == b"av1C").unwrap() + 4;
    wrong[pos + 3] = 0xe0;
    assert!(
        ImageIndex::parse(&wrong)
            .unwrap()
            .preflight_avif_grid()
            .is_err()
    );
    let mut file = file;
    let pos = file.windows(4).position(|s| s == b"ispe").unwrap() + 8;
    let n = u32::from_be_bytes(file[pos..pos + 4].try_into().unwrap());
    file[pos..pos + 4].copy_from_slice(&(n - 1).to_be_bytes());
    assert!(
        ImageIndex::parse(&file)
            .unwrap()
            .preflight_avif_grid()
            .is_err()
    );
}
