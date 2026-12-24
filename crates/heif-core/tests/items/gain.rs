// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{atom, offset};
use heif_core::{ImageIndex, ItemError, Orientation, PrimaryImage};

const XMP_START: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/" x:xmptk="XMP Core 6.0.0">
<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
<rdf:Description rdf:about="" xmlns:HDRGainMap="http://ns.apple.com/HDRGainMap/1.0/""#;
const VERSION: &str = "<HDRGainMap:HDRGainMapVersion>131072</HDRGainMap:HDRGainMapVersion>";
const XMP_END: &str = "</rdf:RDF></x:xmpmeta>";

fn packet(text: &str) -> String {
    format!(
        "{XMP_START}>\n{VERSION}\n<HDRGainMap:HDRGainMapHeadroom>{text}</HDRGainMap:HDRGainMapHeadroom>\n</rdf:Description>{XMP_END}"
    )
}

fn edge(kind: &[u8; 4], from: u16, to: u16) -> Vec<u8> {
    atom(kind, &[&from.to_be_bytes(), &[0, 1], &to.to_be_bytes()])
}

// Independent auxiliary or two hidden tiles. The base item has no location
// and the unrelated XMP item points outside idat. Neither should be read.
fn file(grid: bool, xmp: &str, extra: &[u8]) -> Vec<u8> {
    fixture(grid, xmp, extra, false)
}

// The nested variant gives the primary a location for joint work accounting.
// Item 4 becomes an identity, borrowing the coded tile at item 7 via dimg.
fn fixture(grid: bool, xmp: &str, extra: &[u8], nested: bool) -> Vec<u8> {
    let info = |id: u8, kind: &[u8; 4]| {
        let mime: &[u8] = if kind == b"mime" {
            b"application/rdf+xml\0"
        } else {
            &[]
        };
        atom(
            b"infe",
            &[&[2, 0, 0, u8::from(id != 1), 0, id, 0, 0], kind, &[0], mime],
        )
    };
    let iinf = atom(
        b"iinf",
        &[
            &[0, 0, 0, 0, 0, 7],
            &info(1, b"hvc1"),
            &info(2, if grid { b"grid" } else { b"hvc1" }),
            &info(3, b"hvc1"),
            &info(4, if nested { b"iden" } else { b"hvc1" }),
            &info(5, b"mime"),
            &info(6, b"mime"),
            &info(7, b"hvc1"),
        ],
    );
    let targets = if grid {
        atom(b"dimg", &[&[0, 2, 0, 2, 0, 4, 0, 3]])
    } else {
        vec![]
    };
    let iref = atom(
        b"iref",
        &[
            &[0; 4],
            &edge(b"auxl", 2, 1),
            &targets,
            &edge(b"cdsc", 5, 2),
            &edge(b"cdsc", 6, 1),
            extra,
        ],
    );
    let ispe = |w: u32, h: u32| atom(b"ispe", &[&[0; 4], &w.to_be_bytes(), &h.to_be_bytes()]);
    let props = atom(
        b"ipco",
        &[
            &ispe(5, 2),
            &ispe(3, 2),
            &atom(b"hvcC", &[&[1; 23]]),
            &atom(
                b"auxC",
                &[&[0; 4], b"urn:com:apple:photo:2020:aux:hdrgainmap\0"],
            ),
            &atom(b"colr", &[b"rICCgain"]),
            &atom(b"irot", &[&[3]]),
            &atom(b"imir", &[&[0]]),
        ],
    );
    let assoc = atom(
        b"ipma",
        &[
            &[0, 0, 0, 0, 0, 0, 0, 5],
            &[0, 1, 3, 1, 3, 7],
            &[0, 2, 5, 1, if grid { 0 } else { 3 }, 4, 0x85, 0x86],
            &[0, 3, 2, 2, 3],
            if nested {
                &[0, 4, 1, 2, 0, 7, 2, 2, 3]
            } else {
                &[0, 4, 2, 2, 3, 0, 7, 3, 1, 3, 4]
            },
        ],
    );
    let mut locations = vec![1, 0, 0, 0, 0x44, 0, 0, 5];
    for (id, pos, len) in [
        (2, 0u32, 8u32),
        (3, 8, 1),
        (if nested { 7 } else { 4 }, 9, 1),
        (5, 10, xmp.len() as u32),
        if nested { (1, 0, 1) } else { (6, u32::MAX, 1) },
    ] {
        locations.extend([0, id, 0, 1, 0, 0, 0, 1]);
        locations.extend(pos.to_be_bytes());
        locations.extend(len.to_be_bytes());
    }
    let meta = atom(
        b"meta",
        &[
            &[0; 4],
            &atom(b"hdlr", &[&[0; 8], b"pict", &[0; 13]]),
            &atom(b"pitm", &[&[0, 0, 0, 0, 0, 1]]),
            &iinf,
            &iref,
            &atom(b"iloc", &[&locations]),
            &atom(b"iprp", &[&props, &assoc]),
            &atom(b"idat", &[&[0, 0, 0, 1, 0, 5, 0, 2], b"AB", xmp.as_bytes()]),
        ],
    );
    [atom(b"ftyp", &[b"heic\0\0\0\0mif1heic"]), meta].concat()
}

#[test]
fn apple_grid_with_identity_resolves_only_its_own_auxiliary_graph() {
    let make = |target| fixture(true, &packet("3.25"), &edge(b"dimg", 4, target), true);
    let mut data = make(7);
    let index = ImageIndex::parse(&data).unwrap();
    let map = index.derived_apple_gain_map().unwrap().unwrap();
    assert_eq!(map.headroom, Some(3.25));
    assert_eq!(map.image.root().item.id, 2);
    assert_eq!(map.image.root().display_size, (2, 5));
    assert_eq!(map.image.node(4).unwrap().inputs, [7]);
    assert_eq!(map.image.node(7).unwrap().item.data.as_ref(), b"B");
    assert!(map.image.node(1).is_none());
    assert!(index.derived_iso_gain_map().unwrap().is_none());
    // An unrelated auxiliary type must not inherit Apple graph support.
    let ty = index.auxiliary_type(2).unwrap();
    let pos = ty.as_ptr().addr() - data.as_ptr().addr() + ty.len() - 1;
    data[pos] = b'x';
    assert!(
        ImageIndex::parse(&data)
            .unwrap()
            .other_auxiliary_images(1)
            .is_err()
    );
    // Neither a cycle back to the gain root nor a link to the master is a tile.
    for target in [2, 1] {
        let bad = make(target);
        assert!(
            ImageIndex::parse(&bad)
                .unwrap()
                .derived_apple_gain_map()
                .is_err()
        );
    }
}

#[test]
fn resolves_camera_grid_and_independent_gain_without_loading_base() {
    for tiled in [true, false] {
        let data = file(tiled, &packet(" 3.25 "), &[]);
        let index = ImageIndex::parse(&data).unwrap();
        let map = index.apple_gain_map().unwrap().unwrap();
        assert_eq!(map.id, 2);
        assert_eq!(map.orientation, [Orientation::Rotate(3)]);
        assert_eq!(map.headroom, Some(3.25));
        match map.image {
            PrimaryImage::Grid(g) => {
                assert!(tiled);
                assert_eq!(g.orientation, map.orientation);
                assert_eq!(g.icc_profile, Some(&b"gain"[..]));
                assert_eq!((g.width, g.height, g.rows, g.columns), (5, 2, 1, 2));
                assert_eq!(g.tiles[0].data.as_ref(), b"B");
                assert_eq!(g.tiles[1].data.as_ref(), b"A");
            }
            PrimaryImage::Coded(c) => {
                assert!(!tiled);
                assert!(c.has_orientation && c.has_transform);
                assert!(c.hevc_config.is_some());
                assert_eq!((c.width, c.height, c.data.len()), (5, 2, 8));
            }
        }
        assert!(index.primary().is_err());
    }
}

#[test]
fn checks_roles_dependencies_and_unrelated_xmp() {
    for edge in [
        edge(b"auxl", 7, 1),
        edge(b"cdsc", 5, 2),
        edge(b"cdsc", 6, 2),
        edge(b"thmb", 2, 1),
        edge(b"base", 4, 1),
        edge(b"auxl", 7, 2),
    ] {
        let data = file(true, &packet("2"), &edge);
        let index = ImageIndex::parse(&data).unwrap();
        assert!(index.apple_gain_map().is_err());
    }
    let mut data = file(true, &packet("4"), &[]);
    let cdsc = offset(&data, b"cdsc");
    data[cdsc + 5] = 1;
    let index = ImageIndex::parse(&data).unwrap();
    assert_eq!(index.apple_gain_map().unwrap().unwrap().headroom, None);
    let auxl = offset(&data, b"auxl");
    data[auxl - 4..auxl].copy_from_slice(b"free");
    assert!(
        ImageIndex::parse(&data)
            .unwrap()
            .apple_gain_map()
            .unwrap()
            .is_none()
    );
}

#[test]
fn xmp_uses_apple_namespace_and_unambiguous_bounded_numbers() {
    let attr = format!(
        r#"{XMP_START} HDRGainMap:HDRGainMapVersion='131072' HDRGainMap:HDRGainMapHeadroom='2.125'/>{XMP_END}"#
    );
    let data = file(false, &attr, &[]);
    assert_eq!(
        ImageIndex::parse(&data)
            .unwrap()
            .apple_gain_map()
            .unwrap()
            .unwrap()
            .headroom,
        Some(2.125)
    );
    for malformed in [
        packet("0.999"),
        packet("129"),
        packet("NaN"),
        packet("inf"),
        packet(""),
        packet("3").replace("131072", "65536"),
        packet("3").replace("ns.apple.com", "ns.invalid"),
        packet("3").replace("</rdf:Description>", ""),
        packet("3").replace(VERSION, &VERSION.repeat(2)),
        packet("3").replace(
            VERSION,
            &format!("{VERSION}<HDRGainMap:HDRGainMapHeadroom>2</HDRGainMap:HDRGainMapHeadroom>"),
        ),
        packet("3").replace(VERSION, &format!("<!-- {VERSION} -->")),
        packet("3").replace("</HDRGainMap:HDRGainMapHeadroom>", "</bad>"),
        format!("<!DOCTYPE x>{attr}"),
    ] {
        let data = file(false, &malformed, &[]);
        assert!(
            ImageIndex::parse(&data).unwrap().apple_gain_map().is_err(),
            "{malformed}"
        );
    }
    let data = file(false, &"x".repeat(65537), &[]);
    assert_eq!(
        ImageIndex::parse(&data)
            .unwrap()
            .apple_gain_map()
            .unwrap_err(),
        ItemError::Limit
    );
}
