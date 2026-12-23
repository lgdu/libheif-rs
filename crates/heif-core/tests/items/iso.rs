// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{atom, offset};
use heif_core::{ImageIndex, IsoGainMapMetadata as Metadata, ItemError, Orientation, PrimaryImage};

fn payload(rgb: bool) -> Vec<u8> {
    let mut b = vec![0, 0, 0, 0, 0, if rgb { 0x80 } else { 0x40 }];
    let mut put = |n: i32, d: u32| {
        b.extend(n.to_be_bytes());
        b.extend(d.to_be_bytes());
    };
    put(0, 1);
    put(5, 2);
    for c in 0..if rgb { 3 } else { 1 } {
        put(-1 - c, 8);
        put(9 + c, 4);
        put(2 + c, 3);
        put(-3 + c, 256);
        put(1 + c, 128);
    }
    b
}

#[test]
fn one_or_three_parameter_sets_with_independent_signed_fields() {
    for rgb in [false, true] {
        let b = payload(rgb);
        let m = Metadata::parse_tmap(&b).unwrap();
        assert_eq!(m.base_hdr_headroom, 0.);
        assert_eq!(m.alternate_hdr_headroom, 2.5);
        assert_eq!(m.use_base_colour_space, !rgb);
        assert_eq!(m.channels, if rgb { 3 } else { 1 });
        for c in 0..3 {
            let i = if rgb { c as f64 } else { 0. };
            assert_eq!(m.gain_map_min[c], (-1. - i) / 8.);
            assert_eq!(m.gain_map_max[c], (9. + i) / 4.);
            assert_eq!(m.gamma[c], (2. + i) / 3.);
            assert_eq!(m.base_offset[c], (-3. + i) / 256.);
            assert_eq!(m.alternate_offset[c], (1. + i) / 128.);
        }
        for end in 0..b.len() {
            assert!(Metadata::parse_tmap(&b[..end]).is_err());
        }
        for denominator in (10..b.len()).step_by(8) {
            let mut zero = b.clone();
            zero[denominator..denominator + 4].fill(0);
            assert!(Metadata::parse_tmap(&zero).is_err());
        }
        let mut extra = b;
        extra.push(1);
        assert!(Metadata::parse_tmap(&extra).is_err());
    }
}

#[test]
fn versions_reserved_flags_and_exact_rational_range() {
    let b = payload(false);
    for (index, bit) in [(0, 1), (2, 1), (5, 8), (5, 0x20), (5, 1)] {
        let mut invalid = b.clone();
        invalid[index] |= bit;
        assert!(Metadata::parse_tmap(&invalid).is_err());
    }
    let mut zero = b.clone();
    zero[38..42].fill(0);
    assert!(Metadata::parse_tmap(&zero).is_err());
    let mut boundary = b;
    boundary[14..18].fill(255);
    boundary[38..42].fill(255);
    boundary[22..26].copy_from_slice(&i32::MIN.to_be_bytes());
    boundary[34..38].fill(255);
    let fields = Metadata::parse_tmap(&boundary).unwrap();
    assert_eq!(fields.gamma[0], f64::from(u32::MAX) / 3.);
    assert_eq!(fields.alternate_hdr_headroom, f64::from(u32::MAX) / 2.);
    assert_eq!(fields.gain_map_min[0], f64::from(i32::MIN) / 8.);
    // These rational numbers round to the same f64 but min is larger.
    let n = i32::MAX;
    for (slot, word) in boundary[22..38]
        .chunks_exact_mut(4)
        .zip([n - 1, n, n - 2, n - 1])
    {
        slot.copy_from_slice(&word.to_be_bytes());
    }
    assert!(Metadata::parse_tmap(&boundary).is_err());
}

fn dimg(from: u8, to: &[u8]) -> Vec<u8> {
    let ids: Vec<_> = to.iter().flat_map(|&id| [0, id]).collect();
    atom(b"dimg", &[&[0, from, 0, to.len() as u8], &ids])
}

// No Apple auxC, auxl or XMP. The tmap points at the visible base and a
// hidden gain input. Its two extents surround the coded data in idat.
fn file(tiled: bool, fields: &[u8], edges: &[u8]) -> Vec<u8> {
    file_with_codec(tiled, fields, edges, false)
}

fn file_with_codec(tiled: bool, fields: &[u8], edges: &[u8], av1: bool) -> Vec<u8> {
    let codec = if av1 { b"av01" } else { b"hvc1" };
    let info = |id: u8, kind: &[u8; 4]| {
        atom(
            b"infe",
            &[
                &[2, 0, 0, u8::from(id != 1 && id != 3), 0, id, 0, 0],
                kind,
                &[0],
            ],
        )
    };
    let iinf = atom(
        b"iinf",
        &[
            &[0, 0, 0, 0, 0, 6],
            &info(1, codec),
            &info(2, if tiled { b"grid" } else { codec }),
            &info(3, b"tmap"),
            &info(4, codec),
            &info(5, codec),
            &info(6, b"tmap"),
        ],
    );
    let tile_refs = if tiled { dimg(2, &[5, 4]) } else { vec![] };
    let ispe = |w, h| atom(b"ispe", &[&[0, 0, 0, 0, 0, 0, 0, w, 0, 0, 0, h]]);
    let ipco = atom(
        b"ipco",
        &[
            &ispe(8, 4),
            &ispe(4, 2),
            &ispe(4, 8),
            &ispe(2, 2),
            &atom(b"irot", &[&[3]]),
            &atom(b"irot", &[&[0]]),
            &if av1 {
                atom(b"av1C", &[&[0x81, 0x20, 0, 0]])
            } else {
                atom(b"hvcC", &[&[1; 23]])
            },
            &atom(b"colr", &[b"profbase-icc"]),
            &atom(b"imir", &[&[0]]),
        ],
    );
    let ipma = atom(
        b"ipma",
        &[
            &[0, 0, 0, 0, 0, 0, 0, 5],
            &[0, 1, 5, 1, 0x85, 7, 0x88, 0x89],
            &[0, 2, 3, 2, 0x85, if tiled { 0 } else { 7 }],
            &[0, 3, 2, 3, 0x86],
            &[0, 4, 2, 4, 7, 0, 5, 2, 4, 7],
        ],
    );
    let mut locations = vec![1, 0, 0, 0, 0x44, 0, 0, 5];
    let split = 7;
    let mut idat = fields[..split].to_vec();
    idat.extend([0, 0, 0, 1, 0, 4, 0, 2, b'A', b'B']);
    idat.extend(&fields[split..]);
    for (id, extents) in [
        (1, vec![(split + 8, 2)]),
        (2, vec![(split, 8)]),
        (3, vec![(0, split), (split + 10, fields.len() - split)]),
        (4, vec![(split + 8, 1)]),
        (5, vec![(split + 9, 1)]),
    ] {
        locations.extend([0, id, 0, 1, 0, 0, 0, extents.len() as u8]);
        for (pos, len) in extents {
            locations.extend((pos as u32).to_be_bytes());
            locations.extend((len as u32).to_be_bytes());
        }
    }
    let meta = atom(
        b"meta",
        &[
            &[0; 4],
            &atom(b"hdlr", &[&[0; 8], b"pict", &[0; 13]]),
            &atom(b"pitm", &[&[0, 0, 0, 0, 0, 1]]),
            &iinf,
            &atom(b"iref", &[&[0; 4], edges, &tile_refs]),
            &atom(b"iloc", &[&locations]),
            &atom(b"iprp", &[&ipco, &ipma]),
            &atom(b"idat", &[&idat]),
        ],
    );
    let brand = if av1 {
        b"avif\0\0\0\0mif1avif"
    } else {
        b"heic\0\0\0\0mif1heic"
    };
    [atom(b"ftyp", &[brand]), meta].concat()
}

#[test]
fn avif_direct_base_moves_its_ordered_transforms_and_icc_to_the_canvas() {
    for tiled in [false, true] {
        let file = file_with_codec(tiled, &payload(true), &dimg(3, &[1, 2]), true);
        let index = ImageIndex::parse(&file).unwrap();
        let base = index.iso_primary_grid().unwrap();
        assert_eq!(
            (base.columns, base.rows, base.width, base.height),
            (1, 1, 8, 4)
        );
        assert_eq!(base.icc_profile, Some(b"base-icc".as_slice()));
        assert_eq!(
            base.orientation,
            [Orientation::Rotate(3), Orientation::Mirror(0)]
        );
        let item = &base.tiles[0];
        assert_eq!(item.data.as_ref(), b"AB");
        assert!(!item.has_orientation && !item.has_transform);
        assert_eq!(item.av1_config, Some([0x81, 0x20, 0, 0].as_slice()));
        let gain = index.iso_gain_map().unwrap().unwrap();
        assert_eq!(gain.orientation, [Orientation::Rotate(3)]);
        match gain.image {
            PrimaryImage::Coded(item) => {
                assert!(!tiled);
                assert!(item.has_orientation && item.has_transform);
                assert_eq!(item.kind, *b"av01");
            }
            PrimaryImage::Grid(grid) => {
                assert!(tiled);
                assert_eq!(grid.orientation, gain.orientation);
                assert_eq!(grid.tiles[0].data.as_ref(), b"B");
                assert_eq!(grid.tiles[1].data.as_ref(), b"A");
            }
        }
    }
}

#[test]
fn tmap_resolves_independent_and_tiled_gain_without_apple_metadata() {
    for tiled in [false, true] {
        let b = file(tiled, &payload(false), &dimg(3, &[1, 2]));
        let index = ImageIndex::parse(&b).unwrap();
        assert!(index.apple_gain_map().unwrap().is_none());
        let map = index.iso_gain_map().unwrap().unwrap();
        assert_eq!((map.id, map.tmap_id), (2, 3));
        assert_eq!(map.orientation, [Orientation::Rotate(3)]);
        assert_eq!(map.metadata, Metadata::parse_tmap(&payload(false)).unwrap());
        match map.image {
            PrimaryImage::Coded(c) => {
                assert!(!tiled);
                assert!(c.has_orientation);
                assert_eq!(c.data.len(), 8);
            }
            PrimaryImage::Grid(g) => {
                assert!(tiled);
                assert_eq!(g.orientation, map.orientation);
                assert_eq!(g.tiles[0].data.as_ref(), b"B");
                assert_eq!(g.tiles[1].data.as_ref(), b"A");
            }
        }
    }
}

#[test]
fn rejects_ambiguous_or_malformed_pairs_and_skips_unrelated_tmap() {
    for refs in [
        dimg(3, &[1]),
        dimg(3, &[2, 1]),
        dimg(3, &[1, 1]),
        dimg(3, &[1, 2, 4]),
        dimg(3, &[1, 6]),
        [dimg(3, &[1]), dimg(3, &[2])].concat(),
        [dimg(3, &[1, 2]), dimg(3, &[4, 5])].concat(),
        [dimg(3, &[1, 2]), dimg(6, &[1, 4])].concat(),
        [dimg(3, &[1, 2]), dimg(2, &[4])].concat(),
        [dimg(3, &[1, 2]), atom(b"thmb", &[&[0, 2, 0, 1, 0, 4]])].concat(),
    ] {
        let b = file(false, &payload(false), &refs);
        assert!(ImageIndex::parse(&b).unwrap().iso_gain_map().is_err());
    }
    for refs in [vec![], dimg(3, &[4, 5])] {
        let b = file(false, &payload(false), &refs);
        assert!(
            ImageIndex::parse(&b)
                .unwrap()
                .iso_gain_map()
                .unwrap()
                .is_none()
        );
    }
}

#[test]
fn checks_tmap_role_geometry_and_extent_budget() {
    let mut over = payload(true);
    over.push(0);
    let b = file(false, &over, &dimg(3, &[1, 2]));
    assert_eq!(
        ImageIndex::parse(&b).unwrap().iso_gain_map().unwrap_err(),
        ItemError::Limit
    );
    let original = file(false, &payload(true), &dimg(3, &[1, 2]));
    assert_eq!(
        ImageIndex::parse(&original)
            .unwrap()
            .iso_gain_map()
            .unwrap()
            .unwrap()
            .metadata
            .channels,
        3
    );
    let tmap = offset(&original, b"tmap");
    let base_rotation = offset(&original, b"irot");
    let map_rotation = base_rotation + 1 + 8;
    for (i, v) in [(tmap - 5, 1), (base_rotation, 0), (map_rotation, 1)] {
        let mut invalid = original.clone();
        invalid[i] = v;
        assert!(ImageIndex::parse(&invalid).unwrap().iso_gain_map().is_err());
    }
}

// An index-only file with a MIME auxiliary and a linked HDR Vivid item.
// Neither auxiliary is a substitute for the ordered dimg gain input.
fn diagnostic_file(fields: &[u8], vivid: &[u8], links: &[u8]) -> Vec<u8> {
    let mut info = vec![0, 0, 0, 0, 0, 5];
    for (id, kind) in [
        (1, b"grid"),
        (2, b"hvc1"),
        (3, b"tmap"),
        (4, b"it35"),
        (5, b"mime"),
    ] {
        info.extend(atom(
            b"infe",
            &[&[2, 0, 0, u8::from(id != 1), 0, id, 0, 0], kind, &[0]],
        ));
    }
    let mut locations = vec![1, 0, 0, 0, 0x44, 0, 0, 2];
    for (id, offset, len) in [(3, 0, fields.len()), (4, fields.len(), vivid.len())] {
        locations.extend([0, id, 0, 1, 0, 0, 0, 1]);
        locations.extend((offset as u32).to_be_bytes());
        locations.extend((len as u32).to_be_bytes());
    }
    let meta = atom(
        b"meta",
        &[
            &[0; 4],
            &atom(b"hdlr", &[&[0; 8], b"pict", &[0; 13]]),
            &atom(b"pitm", &[&[0, 0, 0, 0, 0, 1]]),
            &atom(b"iinf", &[&info]),
            &atom(b"iref", &[&[0; 4], &dimg(3, &[1, 2]), links]),
            &atom(b"iloc", &[&locations]),
            &atom(b"idat", &[fields, vivid]),
        ],
    );
    [
        atom(b"ftyp", &[b"heic\0\0\0\0mif1heic"]),
        meta,
        atom(b"mdat", &[&[42; 8]]),
    ]
    .concat()
}

#[test]
fn diagnostics_distinguish_suffix_mime_zero_fractions_and_vivid_framing() {
    use heif_core::{IsoGainMapDiagnostics, VividGainMapDiagnostics};
    let mut fields = payload(false);
    for d in (26..fields.len()).step_by(8) {
        fields[d..d + 4].fill(0);
    }
    let mut vivid = vec![0x26, 0, 4, 0, 7, 2, 2, 1, 1, 0, 0, 4, 0, 0, 0, 0, 0, 63];
    vivid.extend([0; 61]);
    let links = [
        atom(b"cdsc", &[&[0, 4, 0, 1, 0, 3]]),
        atom(b"auxl", &[&[0, 5, 0, 1, 0, 1]]),
    ]
    .concat();
    let mut b = diagnostic_file(&fields, &vivid, &links);
    assert_eq!(
        ImageIndex::parse(&b).unwrap_err(),
        ItemError::Invalid("image reference")
    );
    b.extend([0xff; 12]);
    assert_eq!(ImageIndex::parse(&b).unwrap_err(), ItemError::Truncated);
    let observation = IsoGainMapDiagnostics::inspect(&b).unwrap().unwrap();
    assert_eq!(
        observation,
        IsoGainMapDiagnostics {
            base_id: 1,
            tmap_id: 3,
            gain_id: 2,
            trailing_bytes: 12,
            mime_auxiliary_references: 1,
            zero_denominators: 5,
            metadata_error: Some(ItemError::Invalid("tmap denominator")),
            vivid: Some(VividGainMapDiagnostics {
                item_id: 4,
                declared_bytes: 63,
                available_bytes: 61,
                components: Some(0)
            })
        }
    );
    // The fixture has no iprp. Missing property storage cannot suppress
    // structural observations about the two damaged metadata records.
    assert!(IsoGainMapDiagnostics::inspect_with_hdr_metadata(&b).is_err());
    // The diagnostics path never changes the strict outcome.
    let b = diagnostic_file(&fields, &vivid, &[]);
    assert_eq!(
        ImageIndex::parse(&b).unwrap().iso_gain_map().unwrap_err(),
        ItemError::Invalid("tmap denominator")
    );
}

#[test]
fn diagnostics_never_search_for_a_tmap_in_unrelated_bytes() {
    use heif_core::IsoGainMapDiagnostics;
    let fields = payload(true);
    let b = file(false, &fields, &dimg(3, &[1, 2]));
    let obs = IsoGainMapDiagnostics::inspect(&b).unwrap().unwrap();
    assert_eq!(
        (
            obs.trailing_bytes,
            obs.mime_auxiliary_references,
            obs.zero_denominators,
            obs.metadata_error,
            obs.vivid
        ),
        (0, 0, 0, None, None)
    );
    assert_eq!(
        IsoGainMapDiagnostics::inspect(&file(false, &fields, &[])).unwrap(),
        None
    );
    let vivid = [0x26, 0, 4, 0, 7, 2, 2, 1, 1, 0, 0, 4, 0, 0, 0, 0, 0, 1, 3];
    let unrelated = atom(b"cdsc", &[&[0, 4, 0, 1, 0, 1]]);
    let b = diagnostic_file(&fields, &vivid, &unrelated);
    assert!(
        IsoGainMapDiagnostics::inspect(&b)
            .unwrap()
            .unwrap()
            .vivid
            .is_none()
    );
    for suffix in [
        b"\0\0\0\x10mdat".as_slice(),
        b"\0\0\0\x10meta",
        b"\0\0\0\x10",
        b"\0\0\0\x10uuid",
    ] {
        let with_suffix = [b.as_slice(), suffix].concat();
        assert_eq!(
            IsoGainMapDiagnostics::inspect(&with_suffix),
            Err(ItemError::Truncated)
        );
    }
    let linked = atom(b"cdsc", &[&[0, 4, 0, 1, 0, 3]]);
    for n in 10..18 {
        let truncated = diagnostic_file(&fields, &vivid[..n], &linked);
        assert!(IsoGainMapDiagnostics::inspect(&truncated).is_err());
    }
    let duplicate = diagnostic_file(&fields, &vivid, &linked.repeat(2));
    assert!(IsoGainMapDiagnostics::inspect(&duplicate).is_err());
    let invalid = diagnostic_file(&fields[..fields.len() - 1], &vivid, &linked);
    assert!(IsoGainMapDiagnostics::inspect(&invalid).is_err());
    let other = diagnostic_file(&fields, &[0x27; 32], &linked);
    assert!(
        IsoGainMapDiagnostics::inspect(&other)
            .unwrap()
            .unwrap()
            .vivid
            .is_none()
    );
    let malformed = diagnostic_file(&fields, &vivid, &atom(b"auxl", &[&[0, 5, 0, 1, 0, 2]]));
    assert!(IsoGainMapDiagnostics::inspect(&malformed).is_err());
}

#[test]
fn vivid_layout_requires_one_link_and_a_whole_consistent_record() {
    use heif_core::VividLayout;
    let fields = payload(false);
    let links = atom(b"cdsc", &[&[0, 4, 0, 1, 0, 3]]);
    let check = |v: &[u8], refs: &[u8]| {
        let file = diagnostic_file(&fields, v, refs);
        ImageIndex::parse(&file)?.vivid_layout()
    };
    let mut vivid = vec![0x26, 0, 4, 0, 7, 2, 2, 1, 0, 0, 0, 33, 0, 28];
    vivid.extend([0; 28]);
    vivid.extend([0, 1, 42]);
    assert_eq!(
        check(&vivid, &links).unwrap(),
        Some(VividLayout::MetadataOnly)
    );
    assert_eq!(check(&vivid, &[]).unwrap(), None);
    assert!(check(&vivid, &links.repeat(2)).is_err());
    let shared = atom(b"cdsc", &[&[0, 4, 0, 2, 0, 3, 0, 1]]);
    assert_eq!(
        check(&vivid, &shared),
        Err(ItemError::Invalid("shared Vivid record"))
    );
    let mut extra = vivid.clone();
    extra.push(0);
    assert!(check(&extra, &links).is_err());
    vivid[8] = 1;
    vivid.extend([0, 61, 1]);
    vivid.extend_from_slice(&fields[22..]);
    vivid.extend([0; 20]);
    assert_eq!(
        check(&vivid, &links).unwrap(),
        Some(VividLayout::MatchingCurve)
    );
    for pos in [11, 13, 43, 46, 47, 48, 87] {
        let mut damaged = vivid.clone();
        damaged[pos] ^= 1;
        assert!(
            !matches!(check(&damaged, &links), Ok(Some(_))),
            "offset {pos}"
        );
    }
    for end in 10..vivid.len() {
        assert!(
            !matches!(check(&vivid[..end], &links), Ok(Some(_))),
            "length {end}"
        );
    }
}

#[test]
fn static_display_properties_are_distinct_even_with_an_invalid_curve() {
    use heif_core::IsoGainMapDiagnostics;
    let mut fields = payload(false);
    fields[26..30].fill(0);
    let mut b = diagnostic_file(&fields, &[], &[]);
    let ipco = atom(
        b"ipco",
        &[
            &atom(b"clli", &[&[0, 100, 0, 70]]),
            &atom(b"clli", &[&[3, 232, 0, 200]]),
        ],
    );
    let ipma = atom(
        b"ipma",
        &[&[0, 0, 0, 0, 0, 0, 0, 2, 0, 1, 1, 1, 0, 3, 1, 2]],
    );
    let iprp = atom(b"iprp", &[&ipco, &ipma]);
    let meta = b.windows(4).position(|x| x == b"meta").unwrap() - 4;
    let size = u32::from_be_bytes(b[meta..meta + 4].try_into().unwrap()) as usize;
    b[meta..meta + 4].copy_from_slice(&((size + iprp.len()) as u32).to_be_bytes());
    b.splice(meta + size..meta + size, iprp);
    b.extend([0xff; 12]);
    let (d, [base, tmap, gain]) = IsoGainMapDiagnostics::inspect_with_hdr_metadata(&b)
        .unwrap()
        .unwrap();
    assert_eq!(d.zero_denominators, 1);
    assert_eq!(d.trailing_bytes, 12);
    assert_eq!(
        base.content_light_level.unwrap().max_content_light_level,
        100
    );
    assert_eq!(
        tmap.content_light_level.unwrap().max_content_light_level,
        1000
    );
    assert_eq!(gain, heif_core::HdrMetadata::default());
    assert_eq!(ImageIndex::parse(&b).unwrap_err(), ItemError::Truncated);
}

#[test]
fn newer_writers_may_append_after_the_complete_supported_metadata() {
    for three in [false, true] {
        let mut v = payload(three);
        let expected = Metadata::parse_tmap(&v).unwrap();
        v[4] = 99;
        for n in 0..v.len() {
            assert!(Metadata::parse_tmap(&v[..n]).is_err());
        }
        v.extend_from_slice(&42u32.to_be_bytes());
        assert_eq!(Metadata::parse_tmap(&v).unwrap(), expected);
        v[2] = 1;
        assert!(Metadata::parse_tmap(&v).is_err());
        v[2] = 0;
        v.resize(65537, 0);
        assert!(Metadata::parse_tmap(&v).is_err());
    }
}
