// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_core::{ImageIndex, ItemError};

fn atom(kind: &[u8; 4], parts: &[&[u8]]) -> Vec<u8> {
    let mut out = vec![0; 4];
    out.extend(kind);
    for p in parts {
        out.extend_from_slice(p);
    }
    let size = out.len() as u32;
    out[..4].copy_from_slice(&size.to_be_bytes());
    out
}

// 1 = rotated 3×2 grid, 2 = 2×2 mask, 3 = identity of 2 with a mirror.
// The last column of the second tile falls outside the grid canvas.
fn file(bits: u8, width: u8, children: &[u8], target: u8) -> Vec<u8> {
    let mut info = Vec::new();
    for (id, ty) in [(1, b"grid"), (2, b"mski"), (3, b"iden")] {
        info.extend(atom(b"infe", &[&[2, 0, 0, 0, 0, id, 0, 0], ty, &[0]]));
    }
    let ispe = |w| atom(b"ispe", &[&[0; 7], &[w, 0, 0, 0, 2]]);
    let props = atom(
        b"ipco",
        &[
            &ispe(3),
            &ispe(2),
            &ispe(width),
            &atom(b"mskC", &[&[0; 4], &[bits]]),
            &atom(b"irot", &[&[1]]),
            &atom(b"imir", &[&[1]]),
        ],
    );
    let assocs = atom(
        b"ipma",
        &[
            &[0; 7],
            &[3, 0, 1, 2, 1, 0x85, 0, 2, 2, 2, 0x84, 0, 3, 2, 3, 0x86],
        ],
    );
    let mut data = vec![0, 0, 0, 1, 0, 3, 0, 2];
    for x in 1..=4 {
        data.push(x);
        if bits == 16 {
            data.push(255 - x);
        }
    }
    let mut loc = vec![1, 0, 0, 0, 0x44, 0, 0, 2];
    for (id, offset, len) in [(1, 0u32, 8u32), (2, 8, data.len() as u32 - 8)] {
        loc.extend([0, id, 0, 1, 0, 0, 0, 1]);
        loc.extend(offset.to_be_bytes());
        loc.extend(len.to_be_bytes());
    }
    let loc = atom(b"iloc", &[&loc]);
    let mut grid = vec![0, 1, 0, children.len() as u8];
    for &child in children {
        grid.extend([0, child]);
    }
    let refs = atom(
        b"iref",
        &[
            &[0; 4],
            &atom(b"dimg", &[&grid]),
            &atom(b"dimg", &[&[0, 3, 0, 1, 0, target]]),
        ],
    );
    let meta = atom(
        b"meta",
        &[
            &[0; 4],
            &atom(b"hdlr", &[&[0; 8], b"pict", &[0; 13]]),
            &atom(b"iinf", &[&[0; 5], &[3], &info]),
            &atom(b"pitm", &[&[0; 5], &[1]]),
            &atom(b"iprp", &[&props, &assocs]),
            &loc,
            &refs,
            &atom(b"idat", &[&data]),
        ],
    );
    [atom(b"ftyp", &[b"mif1\0\0\0\0mif1"]), meta].concat()
}

#[test]
fn rotated_clipped_mask_grid_keeps_child_transforms_and_wide_samples() {
    for depth in [8, 16] {
        let data = file(depth, 2, &[2, 3], 2);
        let index = ImageIndex::parse(&data).unwrap();
        assert!(index.uses_mask_codec(1));
        assert_eq!(index.mask_geometry(1).unwrap(), ((3, 2), (2, 3), depth));
        let expected = |pixels: [u8; 6]| {
            pixels
                .into_iter()
                .flat_map(|x| [x, 255 - x].into_iter().take((depth / 8) as usize))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            index.mask_plane(1, true).unwrap().bytes,
            expected([1, 2, 2, 3, 4, 4])
        );
        assert_eq!(
            index.mask_image(1).unwrap().bytes,
            expected([2, 4, 2, 4, 1, 3])
        );
    }
}

#[test]
fn mask_grid_rejects_cycles_wrong_identity_and_incomplete_coverage() {
    for ids in [&[2][..], &[2, 3, 2]] {
        let data = file(8, 2, ids, 2);
        assert!(ImageIndex::parse(&data).unwrap().mask_image(1).is_err());
    }
    let data = file(8, 2, &[2, 3], 1);
    assert_eq!(
        ImageIndex::parse(&data).unwrap().mask_image(1),
        Err(ItemError::Invalid("mask cycle"))
    );
    let data = file(8, 1, &[2, 3], 2);
    let index = ImageIndex::parse(&data).unwrap();
    assert_eq!(index.mask_geometry(3).unwrap().0, (1, 2));
    assert_eq!(
        index.mask_image(3),
        Err(ItemError::Invalid("identity mask dimensions"))
    );
}
