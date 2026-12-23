// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{atom, document, offset};
use heif_core::{Grid, ImageIndex, ItemError, Orientation, PrimaryImage, PrimaryItem, grid_crop};
use std::borrow::Cow;

const ROOT: u32 = 70_001;
const A: u32 = 70_002;
const B: u32 = 70_003;
const AUX: u32 = 70_004;
const MAP: u32 = 70_005;
const TMAP: u32 = 70_006;
const META: u32 = 70_007;
const GAIN_TYPE: &[u8] = b"urn:com:apple:photo:2020:aux:hdrgainmap";
const ALPHA_TYPE: &[u8] = b"urn:mpeg:hevc:2015:auxid:1";
const TILES: [u32; 4] = [B, A, A, B];
const SMALL: &[u8] = &[0, 0, 1, 1, 0, 7, 0, 3];

fn link(kind: &[u8; 4], source: u32, targets: &[u32]) -> Vec<u8> {
    let mut bytes = source.to_be_bytes().to_vec();
    bytes.extend((targets.len() as u16).to_be_bytes());
    for id in targets {
        bytes.extend(id.to_be_bytes());
    }
    atom(kind, &[&bytes])
}

// A 7 x 3 canvas with four 4 x 2 positions and two reused, hidden tiles.
// ID and association widths are deliberately independent of descriptor size.
fn fixture(descriptor: &[u8], targets: &[u32], extra: &[u8]) -> Vec<u8> {
    fixture_with_map(descriptor, targets, extra, GAIN_TYPE)
}

fn fixture_with_map(descriptor: &[u8], targets: &[u32], extra: &[u8], map_type: &[u8]) -> Vec<u8> {
    fixture_with_properties(descriptor, targets, extra, map_type, &[])
}

fn aperture(fields: [i32; 8]) -> Vec<u8> {
    fields.into_iter().flat_map(i32::to_be_bytes).collect()
}

fn fixture_with_properties(
    descriptor: &[u8],
    targets: &[u32],
    extra: &[u8],
    map_type: &[u8],
    overrides: &[(u32, &[u16])],
) -> Vec<u8> {
    let ispe = |w: u32, h: u32| atom(b"ispe", &[&[0; 4], &w.to_be_bytes(), &h.to_be_bytes()]);
    let properties = atom(
        b"ipco",
        &[
            &ispe(7, 3),
            &ispe(4, 2),
            &atom(b"hvcC", &[&[1; 23]]),
            &atom(b"irot", &[&[3]]),
            &atom(b"imir", &[&[1]]),
            &atom(b"colr", &[b"profopaque"]),
            &atom(b"pixi", &[&[0, 0, 0, 0, 3, 8, 8, 8]]),
            &atom(b"auxC", &[&[0; 4], ALPHA_TYPE, &[0]]),
            &atom(b"auxC", &[&[0; 4], map_type, &[0]]),
            &atom(b"colr", &[b"rICCgain"]),
            &ispe(2, 4),
            &atom(b"clap", &[&aperture([4, 1, 2, 1, 0, 1, 0, 1])]),
            &atom(b"clap", &[&aperture([2, 1, 5, 1, -1, 2, 0, 1])]),
            &atom(b"clap", &[&aperture([5, 1, 2, 1, 0, 1, 0, 1])]),
            &ispe(6, 4),
        ],
    );
    let mut info = Vec::new();
    let mut associations = Vec::new();
    for id in [A, ROOT, AUX, B, MAP, TMAP, META] {
        let kind = match id {
            ROOT | MAP => b"grid",
            TMAP => b"tmap",
            META => b"Exif",
            _ => b"hvc1",
        };
        info.extend(atom(
            b"infe",
            &[
                &[3, 0, 0, u8::from(!matches!(id, ROOT | TMAP))],
                &id.to_be_bytes(),
                &[0; 2],
                kind,
                &[0],
            ],
        ));
        let props: &[u16] = match id {
            ROOT => &[1, 0x8005, 0x8004, 0x8006, 7],
            AUX => &[2, 3, 8],
            MAP => &[1, 9, 0x800a],
            TMAP | META => continue,
            _ => &[2, 0x8003, 0x8006],
        };
        let props = overrides
            .iter()
            .find(|(item, _)| *item == id)
            .map_or(props, |v| v.1);
        associations.extend(id.to_be_bytes());
        associations.push(props.len() as u8);
        for prop in props {
            associations.extend(prop.to_be_bytes());
        }
    }
    let mut locations = Vec::new();
    let len = descriptor.len() as u32;
    let mut locate = |id: u32, extents: &[(u32, u32)]| {
        locations.extend(id.to_be_bytes());
        locations.extend([0, 1, 0, 0]);
        locations.extend((extents.len() as u16).to_be_bytes());
        for &(off, size) in extents {
            locations.extend(off.to_be_bytes());
            locations.extend(size.to_be_bytes());
        }
    };
    locate(B, &[(len, 1), (len + 3, 1)]);
    locate(ROOT, &[(0, len)]);
    locate(A, &[(len + 1, 2)]);
    locate(AUX, &[(len + 4, 2)]);
    let meta = atom(
        b"meta",
        &[
            &[0; 4],
            &atom(b"hdlr", &[&[0; 8], b"pict", &[0; 13]]),
            &atom(b"pitm", &[&[1, 0, 0, 0], &ROOT.to_be_bytes()]),
            &atom(b"iinf", &[&[0; 4], &7u16.to_be_bytes(), &info]),
            &atom(
                b"iref",
                &[&[1, 0, 0, 0], &link(b"dimg", ROOT, targets), extra],
            ),
            &atom(
                b"iloc",
                &[&[2, 0, 0, 0, 0x44, 0], &4u32.to_be_bytes(), &locations],
            ),
            &atom(
                b"iprp",
                &[
                    &properties,
                    &atom(
                        b"ipma",
                        &[&[1, 0, 0, 1], &5u32.to_be_bytes(), &associations],
                    ),
                ],
            ),
            &atom(b"idat", &[descriptor, b"BAABCC"]),
        ],
    );
    [atom(b"ftyp", &[b"heic\0\0\0\0mif1heic"]), meta].concat()
}

#[test]
fn grid_and_children_apply_crop_at_their_own_association_position() {
    // A rotates a 2x4 source and B crops a 6x4 source. Both present 4x2.
    let file = fixture_with_properties(
        SMALL,
        &TILES,
        &[],
        GAIN_TYPE,
        &[
            (ROOT, &[1, 4, 13, 5]),
            (A, &[11, 3, 4, 12, 5]),
            (B, &[15, 3, 12, 5]),
        ],
    );
    let mut grid = Grid::parse(&file).unwrap();
    assert_eq!(grid.display_dimensions(), Ok((2, 5)));
    assert_eq!(grid.tile_dimensions(), Ok((4, 2)));
    assert_eq!(grid.crop_index, 1);
    for (i, tile) in grid.tiles.iter().enumerate() {
        assert_eq!(grid.tile_crop_index(i), usize::from(tile.id == A));
        if tile.id == A {
            assert_eq!(
                grid.tile_orientation(i),
                [Orientation::Rotate(3), Orientation::Mirror(1)]
            );
        } else {
            assert_eq!(grid.tile_orientation(i), [Orientation::Mirror(1)]);
        }
        let raw = tile.coded_view();
        assert!(!raw.has_transform && !raw.has_orientation && raw.clean_aperture.is_none());
        assert_eq!(raw.hevc_config, tile.hevc_config);
        assert_eq!(raw.data.as_ptr(), tile.data.as_ptr());
        assert!(matches!(raw.data, Cow::Borrowed(_)));
    }
    assert!(grid.ignore_transformations().is_err());
    assert_eq!(grid.display_dimensions(), Ok((2, 5)));
    assert_eq!(grid.tile_dimensions(), Ok((4, 2)));

    let file = fixture_with_properties(
        SMALL,
        &TILES,
        &[],
        GAIN_TYPE,
        &[(ROOT, &[1, 14, 4, 5]), (B, &[2, 3, 12, 5])],
    );
    let mut grid = Grid::parse(&file).unwrap();
    assert_eq!(grid.crop_index, 0);
    assert_eq!(grid.display_dimensions(), Ok((2, 5)));
    grid.ignore_transformations().unwrap();
    assert_eq!(grid.display_dimensions(), Ok((7, 3)));
    assert!(grid.tile_orientation(0).is_empty());
    assert!(
        grid.tiles
            .iter()
            .all(|tile| !tile.has_transform && tile.clean_aperture.is_none())
    );
}

#[test]
fn refuses_mismatched_transformed_tiles_and_duplicate_operations() {
    for (id, props) in [
        (A, [2, 3, 4, 5]), // Only A transposes to 2x4.
        (A, [2, 3, 5, 5]),
        (B, [2, 3, 12, 12]),
        (ROOT, [1, 5, 4, 4]),
    ] {
        let file = fixture_with_properties(SMALL, &TILES, &[], GAIN_TYPE, &[(id, &props)]);
        assert!(Grid::parse(&file).is_err());
    }
}

// The following three tests exercise the cases from libheif 1.23.7's
// tests/clap_zero_size.cc with a 100x200 aperture at (-25, -25).
#[test]
fn clap_crop_for_a_valid_image_size() {
    let clap = aperture([100, 1, 200, 1, -50, 2, -50, 2]);
    assert_eq!(grid_crop(150, 250, &clap), Ok((0, 0, 100, 200)));
}

#[test]
fn clap_crop_with_zero_image_size() {
    let clap = aperture([100, 1, 200, 1, -50, 2, -50, 2]);
    for (w, h) in [(0, 250), (150, 0), (0, 0)] {
        assert_eq!(
            grid_crop(w, h, &clap),
            Err(ItemError::Invalid("clap dimensions"))
        );
    }
}

#[test]
fn clap_crop_with_oversized_image_size() {
    let clap = aperture([100, 1, 200, 1, -50, 2, -50, 2]);
    let max = 1 << 31;
    for side in [u32::MAX, max + 1] {
        for (w, h) in [(side, 250), (150, side)] {
            assert_eq!(
                grid_crop(w, h, &clap),
                Err(ItemError::Invalid("clap dimensions"))
            );
        }
    }
    let (x, y, w, h) = grid_crop(max, max, &clap).unwrap();
    assert!(x.abs_diff(max / 2 - 75) <= 1 && y.abs_diff(max / 2 - 125) <= 1);
    assert_eq!((w, h), (100, 200));
}

#[test]
fn fractional_apertures_round_origins_before_clipping() {
    let centered = aperture([5, 1, 5, 1, 0, 1, 0, 1]);
    assert_eq!(grid_crop(8, 8, &centered), Ok((1, 2, 5, 5)));
    let fractional = aperture([11, 2, 11, 2, -1, 4, 1, 4]);
    assert_eq!(grid_crop(8, 8, &fractional), Ok((1, 2, 6, 6)));
    let clipped = aperture([6, 1, 6, 1, -2, 1, 2, 1]);
    assert_eq!(grid_crop(8, 8, &clipped), Ok((0, 3, 5, 5)));
    for axis in [1, 3, 5, 7] {
        let mut invalid = centered.clone();
        invalid[4 * axis + 3] = 0;
        assert!(grid_crop(8, 8, &invalid).is_err());
    }
    assert!(grid_crop(8, 8, &centered[..31]).is_err());
    assert!(grid_crop(8, 8, &aperture([5, 1, 5, 1, 10, 1, 0, 1])).is_err());
    assert!(grid_crop(8, 8, &aperture([1, 3, 5, 1, 0, 1, 0, 1])).is_err());
}

#[test]
fn preserves_hidden_reused_tiles_and_association_order() {
    for descriptor in [SMALL, &[0, 1, 1, 1, 0, 0, 0, 7, 0, 0, 0, 3]] {
        let file = fixture(descriptor, &TILES, &[]);
        let PrimaryImage::Grid(grid) = PrimaryImage::parse(&file).unwrap() else {
            panic!("expected a grid");
        };
        assert_eq!((grid.id, grid.width, grid.height), (ROOT, 7, 3));
        assert_eq!((grid.rows, grid.columns), (2, 2));
        assert_eq!(
            grid.orientation,
            [Orientation::Mirror(1), Orientation::Rotate(3)]
        );
        assert_eq!(grid.icc_profile, Some(&b"opaque"[..]));
        assert_eq!(grid.pixel_depths, Some(&[8, 8, 8][..]));
        assert!(!grid.has_auxiliary && !grid.has_alpha);
        assert!(grid.tiles.iter().map(|t| t.id).eq(TILES));
        for tile in grid.tiles {
            assert_eq!((tile.width, tile.height), (4, 2));
            assert_eq!(tile.hevc_config, Some(&[1; 23][..]));
            if tile.id == A {
                assert_eq!(tile.data.as_ref(), b"AA");
                assert!(matches!(tile.data, Cow::Borrowed(_)));
            } else {
                assert_eq!(tile.data.as_ref(), b"BB");
                assert!(matches!(tile.data, Cow::Owned(_)));
            }
        }
        assert_eq!(
            ImageIndex::parse(&file)
                .unwrap()
                .grid()
                .unwrap()
                .tiles
                .len(),
            4
        );
        assert!(PrimaryItem::parse(&file).is_err());
        for size in 0..file.len() {
            assert!(Grid::parse(&file[..size]).is_err());
        }
    }
}

#[test]
fn independent_primary_keeps_its_own_path() {
    let file = document(&[(1, 2)], &[]);
    let PrimaryImage::Coded(image) = PrimaryImage::parse(&file).unwrap() else {
        panic!("expected a coded primary");
    };
    assert_eq!(image.kind, *b"av01");
    assert_eq!(image.data.as_ref(), b"bc");
    assert!(Grid::parse(&file).is_err());
}

#[test]
fn classifies_alpha_and_declines_dependent_tiles() {
    let aux = link(b"auxl", AUX, &[ROOT]);
    let file = fixture(SMALL, &TILES, &aux);
    let grid = Grid::parse(&file).unwrap();
    assert!(grid.has_auxiliary && grid.has_alpha);
    let mut depth = file;
    let ty = offset(&depth, b"auxC") + 4;
    depth[ty + b"urn:mpeg:hevc:2015:auxid:".len()] = b'2';
    let grid = Grid::parse(&depth).unwrap();
    assert!(grid.has_auxiliary && !grid.has_alpha);
    for extra in [
        link(b"prem", ROOT, &[AUX]),
        link(b"auxl", AUX, &[A]),
        link(b"dimg", B, &[ROOT]),
        link(b"base", A, &[B]),
        [aux.clone(), aux].concat(),
    ] {
        assert!(Grid::parse(&fixture(SMALL, &TILES, &extra)).is_err());
    }
}

#[test]
fn hevc_per_tile_masks_require_a_single_codec_and_uniform_association() {
    let mut refs = link(b"auxl", AUX, &[A, B]);
    for associated in [false, true] {
        if associated {
            refs.extend(link(b"prem", A, &[AUX]));
            let mixed = fixture(SMALL, &TILES, &refs);
            assert_eq!(
                Grid::parse(&mixed).unwrap_err(),
                ItemError::Unsupported("mixed grid alpha association")
            );
            refs.extend(link(b"prem", B, &[AUX]));
        }
        let file = fixture(SMALL, &TILES, &refs);
        let index = ImageIndex::parse(&file).unwrap();
        let color = index.grid().unwrap();
        assert!(color.has_alpha);
        let coverage = index.heic_alpha_grid().unwrap().unwrap();
        assert!(!coverage.has_alpha && !coverage.has_auxiliary);
        assert_eq!(coverage.orientation, color.orientation);
        assert_eq!(coverage.tiles.len(), TILES.len());
        assert!(
            coverage
                .tiles
                .iter()
                .all(|t| t.id == AUX && t.data.as_ref() == b"CC")
        );
        assert!(index.avif_alpha_grid().is_err());

        // The second coded entry in iinf is AUX.
        let mut mixed = file;
        let pos = mixed
            .windows(4)
            .enumerate()
            .filter(|(_, v)| *v == b"hvc1")
            .nth(1)
            .unwrap()
            .0;
        mixed[pos..pos + 4].copy_from_slice(b"av01");
        assert_eq!(
            Grid::parse(&mixed).unwrap_err(),
            ItemError::Unsupported("dependent grid tile")
        );
    }
}

#[test]
fn gain_grid_has_its_own_essential_icc_and_can_coexist_with_shared_alpha() {
    // Give the gain grid no location. Classifying the auxiliary must not
    // fetch its descriptor or apply its profile to the primary.
    let mut refs = [
        link(b"dimg", MAP, &TILES),
        link(b"auxl", MAP, &[ROOT]),
        link(b"dimg", TMAP, &[ROOT, MAP]),
    ]
    .concat();
    let file = fixture(SMALL, &TILES, &refs);
    let index = ImageIndex::parse(&file).unwrap();
    assert_eq!(index.other_auxiliary_images(ROOT).unwrap(), [MAP]);
    assert_eq!(index.auxiliary_type(MAP).unwrap(), GAIN_TYPE);
    let grid = index.grid().unwrap();
    assert!(grid.has_auxiliary && !grid.has_alpha);
    assert_eq!(grid.icc_profile, Some(&b"opaque"[..]));

    refs.extend(link(b"auxl", AUX, &[ROOT, TMAP]));
    let file = fixture(SMALL, &TILES, &refs);
    let index = ImageIndex::parse(&file).unwrap();
    assert!(index.top_level_images().map(|item| item.id).eq([ROOT]));
    assert!(index.auxiliary_images(TMAP).eq([AUX]));
    assert_eq!(index.alpha_image_id(ROOT).unwrap(), Some(AUX));
    assert!(index.grid().unwrap().has_alpha);

    // Only recognised ICC payload types are accepted for essential colr.
    let mut malformed = file;
    let end = offset(&malformed, b"rICC");
    malformed[end - 4..end].copy_from_slice(b"????");
    assert_eq!(
        Grid::parse(&malformed).unwrap_err(),
        ItemError::Unsupported("essential color profile")
    );
}

#[test]
fn gain_grid_exceptions_do_not_allow_invalid_dependencies() {
    let aux = link(b"auxl", MAP, &[ROOT]);
    let refs = [aux.clone(), link(b"dimg", MAP, &TILES)].concat();
    let alpha = fixture_with_map(SMALL, &TILES, &refs, ALPHA_TYPE);
    assert_eq!(
        Grid::parse(&alpha).unwrap_err(),
        ItemError::Unsupported("dependent auxiliary image")
    );
    for edge in [
        link(b"dimg", MAP, &[ROOT]),
        link(b"dimg", MAP, &[META]),
        link(b"auxl", AUX, &[MAP]),
        link(b"base", MAP, &[A]),
    ] {
        let file = fixture(SMALL, &TILES, &[aux.clone(), edge].concat());
        assert_eq!(
            Grid::parse(&file).unwrap_err(),
            ItemError::Unsupported("dependent auxiliary image")
        );
    }
    for edge in [
        link(b"auxl", AUX, &[ROOT, META]),
        link(b"auxl", TMAP, &[ROOT]),
        link(b"thmb", AUX, &[TMAP]),
    ] {
        let file = fixture(SMALL, &TILES, &edge);
        assert_eq!(
            ImageIndex::parse(&file).unwrap_err(),
            ItemError::Invalid("image reference")
        );
    }
}

#[test]
fn validates_descriptor_references_and_coverage() {
    for malformed in [
        &[0, 0, 1, 1, 0, 7, 0][..],
        &[0, 0, 1, 1, 0, 7, 0, 3, 0],
        &[1, 0, 1, 1, 0, 7, 0, 3],
        &[0, 2, 1, 1, 0, 7, 0, 3],
        &[0, 1, 1, 1, 0, 7, 0, 3],
        &[0, 0, 1, 1, 0, 8, 0, 3],
        &[0, 0, 0, 3, 0, 7, 0, 3],
        &[0, 0, 255, 255, 0, 7, 0, 3],
    ] {
        assert!(Grid::parse(&fixture(malformed, &TILES, &[])).is_err());
    }
    for refs in [&[A, B][..], &[A, B, A, ROOT], &[A, 999, A, B], &[B; 1001]] {
        assert!(Grid::parse(&fixture(SMALL, refs, &[])).is_err());
    }
}

#[test]
fn rejects_invalid_tile_metadata_and_locations() {
    for (tag, relative, value) in [
        (b"irot", 0, 4),
        (b"imir", 0, 2),
        (b"infe", 9, 1),   // protected tile
        (b"iloc", 15, 3),  // external construction method
        (b"iloc", 17, 1),  // external data reference
        (b"iloc", 23, 42), // out-of-bounds tile
        (b"ipma", 14, 1),  // first tile associated with canvas ispe
    ] {
        let mut file = fixture(SMALL, &TILES, &[]);
        let pos = offset(&file, tag) + relative;
        file[pos] = value;
        assert!(Grid::parse(&file).is_err(), "{tag:?}+{relative}");
    }
    let mut file = fixture(SMALL, &TILES, &[]);
    let pos = offset(&file, b"colr");
    file[pos..pos + 4].copy_from_slice(b"????");
    assert_eq!(
        Grid::parse(&file).unwrap_err(),
        ItemError::Unsupported("essential color profile")
    );
}
