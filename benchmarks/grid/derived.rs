// SPDX-License-Identifier: LGPL-3.0-or-later
//! Compressed-input graph fixtures and per-item probes for derived.py.
use heif_avif::PlanarImage;
use heif_core::{DerivedItem, GridTransform, mux_derived};
use std::{env, fs};

mod planes;

fn identity(input: u32, transforms: &[GridTransform]) -> DerivedItem<'_> {
    DerivedItem::Identity { input, transforms }
}

fn grid<'a>(
    size: (u32, u32),
    inputs: &'a [u32],
    transforms: &'a [GridTransform],
) -> DerivedItem<'a> {
    DerivedItem::Grid {
        size,
        inputs,
        transforms,
    }
}

fn crop(left: u32, top: u32, width: u32, height: u32) -> GridTransform {
    GridTransform::Crop {
        left,
        top,
        width,
        height,
    }
}

fn fixtures(codec: &str, a: &[u8], b: &[u8]) {
    use DerivedItem::*;
    use GridTransform::{Mirror, Rotate};
    let write = |name: &str, items: &[DerivedItem<'_>]| {
        let mut graph = String::new();
        for item in items {
            let (kind, inputs): (&str, &[u32]) = match item {
                Coded(_) => (if codec == "avif" { "av01" } else { "hvc1" }, &[]),
                Identity { input, .. } => ("iden", std::slice::from_ref(input)),
                Grid { inputs, .. } => ("grid", inputs),
            };
            graph.push_str(kind);
            for id in inputs {
                graph.push_str(&format!(" {id}"));
            }
            graph.push('\n');
        }
        let file = mux_derived(items).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        fs::write(format!("{name}.heif"), file).unwrap();
        fs::write(format!("{name}.graph"), graph).unwrap();
    };
    let (a, b) = (Coded(a), Coded(b));
    write("iden", &[identity(2, &[]), a]);
    write(
        "iden-chain",
        &[
            identity(2, &[Rotate(3), crop(3, 1, 65, 67), Mirror(0)]),
            identity(3, &[crop(2, 4, 72, 70), Rotate(1)]),
            a,
        ],
    );
    write(
        "iden-grid",
        &[
            identity(2, &[crop(2, 6, 70, 134), Mirror(1)]),
            grid((148, 76), &[3, 4], &[Rotate(1)]),
            a,
            b,
        ],
    );
    write(
        "grid-mixed",
        &[
            grid((148, 76), &[2, 3], &[Mirror(1)]),
            a,
            identity(2, &[Rotate(2)]),
        ],
    );
    write(
        "grid-repeated",
        &[
            grid(
                (140, 134),
                &[2, 3, 3, 2],
                &[crop(2, 4, 136, 128), Rotate(3)],
            ),
            identity(4, &[crop(2, 4, 72, 70), Mirror(0)]),
            identity(5, &[crop(4, 2, 72, 70), Mirror(1)]),
            a,
            b,
        ],
    );
    write(
        "grid-grid",
        &[
            // The first child initializes the canvas; the other two can run in parallel.
            grid((138, 206), &[2, 3, 4], &[Mirror(1), Rotate(1)]),
            grid((148, 76), &[5, 6], &[crop(2, 2, 142, 70)]),
            grid((148, 76), &[6, 5], &[Rotate(2), crop(4, 4, 142, 70)]),
            grid((148, 76), &[6, 6], &[crop(6, 2, 142, 70), Mirror(0)]),
            a,
            b,
        ],
    );
    // Both branches share a transformed sub-grid. Its own tiling must still
    // be accessible in its local coordinates, independent of either parent.
    write(
        "grid-iden-grid",
        &[
            grid((136, 140), &[2, 3], &[crop(3, 1, 126, 136), Rotate(1)]),
            identity(4, &[Mirror(0)]),
            identity(4, &[Mirror(1)]),
            grid((148, 76), &[5, 6], &[Rotate(3)]),
            a,
            b,
        ],
    );
}

fn same(a: &PlanarImage, b: &PlanarImage) {
    assert_eq!(
        (a.width, a.height, a.format, a.source_color),
        (b.width, b.height, b.format, b.source_color)
    );
    assert!(a.bytes == b.bytes);
}

macro_rules! probe {
    ($codec:ident, $args:ident) => {{
        use $codec as codec;
        let args = &$args;
        if args[1] == "write" {
            let source = planes::input(args);
            let encode = |x| {
                let image = source.extract_area(x, 0, 80, 80).unwrap();
                codec::encode_planar(&image, codec::EncodeMode::Lossless).unwrap()
            };
            fixtures(&args[2], &encode(0), &encode(80));
            return;
        }
        let data = fs::read("grid.heif").unwrap();
        let decoder = codec::DerivedDecoder::new(&data, true).unwrap();
        let graph = fs::read_to_string("graph").unwrap();
        assert_eq!(decoder.image().root().item.id, 1);
        assert_eq!(decoder.image().nodes().len(), graph.lines().count());
        for (index, line) in graph.lines().enumerate() {
            let id = index as u32 + 1;
            let node = decoder.image().node(id).unwrap();
            let mut fields = line.split_whitespace();
            let kind = fields.next().unwrap();
            assert_eq!(node.item.kind, kind.as_bytes());
            assert_eq!(
                node.inputs,
                fields
                    .map(|v| v.parse::<u32>().unwrap())
                    .collect::<Vec<_>>()
            );
            let full = decoder.decode_item_planar(id).unwrap();
            assert_eq!((full.width, full.height), node.display_size);
            let t = decoder.item_tiling(id).unwrap();
            let prefix = if id == 1 {
                String::new()
            } else {
                format!("{id}-")
            };
            if id == 1 {
                assert_eq!(decoder.tiling(), t);
                same(&full, &decoder.decode_planar().unwrap());
                same(&full, &decoder.decode_planar_with_threads(4).unwrap());
                same(&full, &codec::decode_planar(&data).unwrap());
                let rgb = decoder.decode_rgb().unwrap().rgb;
                assert!(rgb == codec::decode(&data).unwrap().rgb);
                if full.format.bit_depth() == 8 {
                    fs::write("rgb.rust", rgb).unwrap();
                } else {
                    fs::write("rgb8.rust", rgb).unwrap();
                    let wide = decoder.decode_wide(codec::WideFormat::RgbLe).unwrap();
                    assert_eq!(wide.bit_depth, full.format.bit_depth());
                    fs::write("rgb.rust", wide.bytes).unwrap();
                }
            }
            planes::dump(&format!("{prefix}planes"), &full, &[]);
            let tile_at = |x, y, clip| {
                let image = match (id, clip) {
                    (1, false) => decoder.decode_tile_planar(x, y),
                    (1, true) => decoder.decode_visible_tile_planar(x, y),
                    (_, false) => decoder.decode_item_tile_planar(id, x, y),
                    (_, true) => decoder.decode_item_visible_tile_planar(id, x, y),
                }
                .unwrap();
                (image, Vec::new())
            };
            let tile_id = |x, y| {
                let lookup = if id == 1 {
                    decoder.tile_id(x, y)
                } else {
                    decoder.item_tile_id(id, x, y)
                };
                if kind == "grid" {
                    lookup.unwrap()
                } else {
                    assert!(lookup.is_err());
                    0
                }
            };
            planes::tiles!(t, full, tile_at, tile_id, prefix);
            assert!(decoder.decode_item_tile_planar(id, t.columns, 0).is_err());
            assert!(
                decoder
                    .decode_item_visible_tile_planar(id, 0, t.rows)
                    .is_err()
            );
        }
        assert!(decoder.decode_item_planar(0).is_err());
    }};
}

fn main() {
    let args: Vec<_> = env::args().collect();
    match args[2].as_str() {
        "avif" => probe!(heif_avif, args),
        "heic" => probe!(heif_heic, args),
        _ => panic!("invalid codec"),
    }
}
