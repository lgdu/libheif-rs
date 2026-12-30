// SPDX-License-Identifier: LGPL-3.0-or-later
//! Edit an existing 2x2 colour/alpha pair without re-encoding. Used by
//! benchmarks/c-api/p213_tiles.py with HEIF_P18_GRID_OUTPUT fixtures.
use heif_core::{ImageIndex, PrimaryItem, RegionWriter};
use std::{env, fs};

fn packet<'a>(index: &ImageIndex<'a>, id: u32, x: u32, y: u32) -> PrimaryItem<'a> {
    match &index.item(id).unwrap().kind {
        b"tili" => {
            let layout = index.tiled_layout(id).unwrap();
            assert_eq!(layout.visible_tile_size(1, 1).unwrap(), (59, 55));
            index.tiled_item(id, x, y).unwrap()
        }
        b"grid" => {
            let inputs: Vec<_> = index
                .references()
                .filter(|r| r.from == id && &r.kind == b"dimg")
                .map(|r| r.to)
                .collect();
            assert_eq!(inputs.len(), 4);
            index.resolve(inputs[(y * 2 + x) as usize]).unwrap()
        }
        _ => panic!("expected grid or tili"),
    }
}

fn main() {
    let args: Vec<_> = env::args_os().collect();
    let original = fs::read(&args[1]).unwrap();
    let before = ImageIndex::parse(&original).unwrap();
    let main = before.primary_id();
    let alpha = before.alpha_image_id(main).unwrap().unwrap();
    // Transfer the top right colour and bottom left mask into the bottom right.
    let changes = [(main, 1, 0), (alpha, 0, 1)];
    let mut edit = RegionWriter::new(&original).unwrap();
    for (id, x, y) in changes {
        edit.replace_tile(id, &[(1, 1)], &packet(&before, id, x, y))
            .unwrap();
    }
    let bytes = edit.write().unwrap();
    let after = ImageIndex::parse(&bytes).unwrap();
    assert_eq!(before.items(), after.items());
    assert!(before.references().eq(after.references()));
    for (id, x, y) in changes {
        let donor = packet(&before, id, x, y);
        assert_ne!(donor.data, packet(&before, id, 1, 1).data);
        assert_eq!(donor.data, packet(&after, id, 1, 1).data);
        for (x, y) in [(0, 0), (1, 0), (0, 1)] {
            assert_eq!(
                packet(&before, id, x, y).data,
                packet(&after, id, x, y).data
            );
        }
    }
    fs::write(&args[2], bytes).unwrap();
}
