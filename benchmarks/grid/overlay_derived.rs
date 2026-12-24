// SPDX-License-Identifier: LGPL-3.0-or-later
//! Exercise opaque derived inputs alongside masks and multiple canvases.
use super::{Pattern, PlanarImage, picture};
use heif_core::{
    DerivedItem, GridTransform, ImageIndex, OverlayInput, OverlayItem, OverlayLayer, PrimaryItem,
    mux_overlay_graph,
};
use std::fs;

fn canvas(layers: &[OverlayLayer]) -> OverlayItem<'_> {
    OverlayItem::Canvas {
        size: (149, 103),
        background: [0x12ff, 0x8071, 0xf83a, 0x8000],
        layers,
        transforms: &[],
    }
}

pub(super) fn fixtures(chroma: usize, bits: u8, encode: impl Fn(PlanarImage) -> Vec<u8>) {
    use DerivedItem::{Coded, Grid, Identity};
    use GridTransform::{Crop, Mirror, Rotate};
    use OverlayItem::Derived;
    let a = encode(picture(chroma, bits, Pattern::Color(73)));
    let b = encode(picture(chroma, bits, Pattern::Color(1111)));
    let mask = encode(picture(0, bits, Pattern::Alpha));
    let alpha = OverlayItem::Coded(OverlayInput {
        color: &b,
        alpha: Some(&mask),
        premultiplied: false,
    });
    let grid = |inputs| Grid {
        size: (126, 74),
        inputs,
        transforms: &[Mirror(0)],
    };
    let identity = Identity {
        input: 2,
        transforms: &[
            Rotate(2),
            Crop {
                left: 4,
                top: 2,
                width: 84,
                height: 54,
            },
            Mirror(1),
        ],
    };
    let tiled = Derived(&[grid(&[2, 3, 3, 2]), Coded(&a), Coded(&b)]);
    let single = Derived(&[identity, Coded(&a)]);
    let grid_iden = Derived(&[
        grid(&[2, 4, 4, 2]),
        Identity {
            input: 3,
            transforms: &[Rotate(2)],
        },
        Coded(&a),
        Coded(&b),
    ]);
    let iden_grid = Derived(&[identity, grid(&[3, 4, 4, 3]), Coded(&b), Coded(&a)]);
    let layer = |id, x, y| OverlayLayer { id, x, y };
    let layers = [layer(2, -9, 15), layer(2, 73, -3)];
    let root = canvas(&layers);
    for (name, graph) in [
        ("grid", tiled),
        ("iden", single),
        ("grid-iden", grid_iden),
        ("iden-grid", iden_grid),
    ] {
        write(name, &[root, graph]);
    }
    write(
        "grid-alpha",
        &[canvas(&[layer(2, -9, 15), layer(3, 73, -3)]), tiled, alpha],
    );
    // The same derived roots appear both in the outer and inner canvas.
    write(
        "nested",
        &[
            canvas(&[layer(3, -9, 15), layer(2, 73, -3), layer(4, 17, 64)]),
            canvas(&[layer(4, 6, 8), layer(3, -3, 30)]),
            grid_iden,
            iden_grid,
        ],
    );
}

fn check_packet(item: &PrimaryItem<'_>, source: &[u8]) {
    let original = PrimaryItem::parse(source).unwrap();
    assert_eq!(item.kind, original.kind);
    assert_eq!(item.data, original.data);
    assert_eq!(item.av1_config, original.av1_config);
    assert_eq!(item.hevc_config, original.hevc_config);
}

// Confirm that remapped references retain the requested local topology and
// packet bytes, independently of comparing the decoded pixels to libheif.
fn write(name: &str, items: &[OverlayItem<'_>]) {
    let file = mux_overlay_graph(items).unwrap();
    let index = ImageIndex::parse(&file).unwrap();
    assert!(index.top_level_images().map(|info| info.id).eq([1]));
    let root = index.overlay_image(1).unwrap();
    let mut next = items.len() as u32 + 1;
    let mut masks = 0;
    for (id, item) in (1u32..).zip(items) {
        match item {
            OverlayItem::Canvas { layers, .. } => {
                let node = if id == 1 {
                    &root
                } else {
                    root.nested(id).unwrap()
                };
                assert_eq!(node.layers, *layers);
            }
            OverlayItem::Coded(source) => {
                check_packet(&root.node(id).unwrap().item, source.color);
                if let Some(mask) = source.alpha {
                    let alpha = root.alpha_id(id).unwrap();
                    check_packet(&root.node(alpha).unwrap().item, mask);
                    masks += 1;
                }
            }
            OverlayItem::Derived(graph) => {
                let input = root.derived(id).unwrap();
                assert_eq!(input.nodes().len(), graph.len());
                let map = |local| if local == 1 { id } else { next + local - 2 };
                for (local, spec) in (1u32..).zip(*graph) {
                    let child = input.node(map(local)).unwrap();
                    match spec {
                        DerivedItem::Coded(color) => check_packet(&child.item, color),
                        DerivedItem::Identity { input, .. } => {
                            assert_eq!(&child.item.kind, b"iden");
                            assert_eq!(child.inputs, [map(*input)]);
                        }
                        DerivedItem::Grid { inputs, .. } => {
                            assert_eq!(&child.item.kind, b"grid");
                            assert!(
                                child
                                    .inputs
                                    .iter()
                                    .copied()
                                    .eq(inputs.iter().copied().map(map))
                            );
                        }
                    }
                }
                next += graph.len() as u32 - 1;
            }
        }
    }
    assert_eq!(index.items().len() as u32, next - 1 + masks);
    fs::write(format!("{name}.heif"), file).unwrap();
}
