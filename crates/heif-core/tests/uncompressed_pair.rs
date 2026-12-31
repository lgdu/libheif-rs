// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_core::{ImageIndex, StillEdits, uncompressed::*};

fn fixture() -> (Image, Image) {
    let [color, mask] = [Layout::yuv(10, Sampling::Yuv420), Layout::mono(12)].map(|mut l| {
        l.columns = 2;
        l.rows = 2;
        let mut im = l.blank(36, 20).unwrap();
        for (k, plane) in im.planes.iter_mut().enumerate() {
            for (i, s) in plane.chunks_exact_mut(2).enumerate() {
                let limit = 1 << l.components[k].depth;
                s.copy_from_slice(&(((i * 47 + k * 927 + 131) % limit) as u16).to_le_bytes());
            }
        }
        im
    });
    (color, mask)
}

#[test]
fn uncompressed_alpha_alignment_and_joint_budget() {
    let (c, mut a) = fixture();
    let data = c.encode_with_external_alpha(&a, true, None).unwrap();
    let pair = AlphaReader::parse(&data).unwrap();
    assert!(pair.premultiplied());
    assert_eq!(pair.tiling().unwrap(), (2, 2));
    let mut expected = c.planes.clone();
    expected.push(a.planes[0].clone());
    let decoded = pair.decode().unwrap();
    assert_eq!(decoded.planes, expected);
    let sample = c.encode_packet().unwrap().len();
    let mask = a.encode_packet().unwrap().len();
    let bound = c.planes.iter().map(Vec::len).sum::<usize>() + sample.max(mask + a.planes[0].len());
    assert_eq!(pair.decode_with_byte_budget(bound).unwrap(), decoded);
    assert!(pair.decode_with_byte_budget(bound - 1).is_err());
    let index = ImageIndex::parse(&data).unwrap();
    assert_eq!(index.alpha_image_id(1).unwrap(), Some(2));
    assert_eq!(
        index.component_descriptions(1).unwrap(),
        decoded.component_descriptions().unwrap()
    );
    assert_eq!(
        decoded
            .component_descriptions()
            .unwrap()
            .get(4)
            .unwrap()
            .depth,
        12
    );
    a.layout.columns = 1;
    let data = c.encode_with_external_alpha(&a, false, None).unwrap();
    let pair = AlphaReader::parse(&data).unwrap();
    assert!(!pair.premultiplied());
    assert!(pair.decode_tile(0, 0).is_err());
    assert_eq!(pair.decode().unwrap(), decoded);
    assert!(decoded.encode_with_external_alpha(&a, false, None).is_err());
    a.width /= 2;
    assert!(c.encode_with_external_alpha(&a, false, None).is_err());
}

#[cfg(feature = "compression")]
#[test]
fn both_tile_directories_resolve_independently_before_full_read() {
    let (color, alpha) = fixture();
    for method in [Compression::Deflate, Compression::Zlib, Compression::Brotli] {
        let data = color
            .encode_with_external_alpha(&alpha, false, Some((method, Units::Tile)))
            .unwrap();
        let pair = AlphaReader::parse(&data).unwrap();
        let mut spoiled = data.clone();
        for raster in pair.rasters() {
            let last = raster.uncompressed_tile_ranges(1, 1).unwrap().unwrap();
            let first = raster.uncompressed_tile_ranges(0, 0).unwrap().unwrap();
            assert_eq!((first.len(), last.len()), (1, 1));
            assert!(first[0].end <= last[0].start && last[0].end <= raster.data.len());
            let offset = raster.data.as_ptr().addr() - data.as_ptr().addr();
            spoiled[offset + first[0].start..offset + first[0].end].fill(0xff);
        }
        let tile = pair.decode_tile(1, 1).unwrap();
        assert_eq!((tile.width, tile.height), (18, 10));
        let damaged = AlphaReader::parse(&spoiled).unwrap();
        assert_eq!(damaged.decode_tile(1, 1).unwrap(), tile);
        assert!(damaged.decode().is_err());
        let full = pair.decode().unwrap();
        for (i, plane) in full.planes.iter().enumerate() {
            let (w, h) = full.layout.dimensions(i, 36, 20).unwrap();
            let stride = 2 * w as usize;
            assert_eq!(tile.layout.dimensions(i, 18, 10).unwrap(), (w / 2, h / 2));
            let expected: Vec<_> = plane
                .chunks_exact(stride)
                .skip(h as usize / 2)
                .flat_map(|row| &row[stride / 2..])
                .copied()
                .collect();
            assert!(tile.planes[i] == expected);
        }
        assert!(full.planes[..3] == color.planes && full.planes[3] == alpha.planes[0]);
    }
}

#[test]
fn one_uri_two_component_ids_across_clipped_grid_edges() {
    let mut edits = StillEdits::default();
    for id in 1..=4 {
        let mut float = Component::unsigned(0x8001, 32);
        float.uri = Some("urn:example:knots".into());
        let int = float.clone();
        float.format = SampleFormat::Float;
        let mut tile = Layout::new(vec![float, int], Interleave::Component)
            .blank(8, 6)
            .unwrap();
        for i in 0..48 {
            let v = id * 100 + i;
            tile.planes[0][4 * i as usize..][..4].copy_from_slice(&(v as f32 / 8.).to_le_bytes());
            tile.planes[1][4 * i as usize..][..4].copy_from_slice(&u32::to_le_bytes(v));
        }
        let file = tile.encode().unwrap();
        let index = ImageIndex::parse(&file).unwrap();
        edits
            .add_metadata(
                id,
                *b"unci",
                &[],
                &[],
                index.raw_item_data(1, 4096).unwrap().into_owned(),
            )
            .unwrap();
        for prop in index.associated_properties(1).unwrap() {
            edits
                .property(
                    id,
                    id,
                    prop.kind,
                    prop.payload.to_vec(),
                    &prop.kind != b"ispe",
                )
                .unwrap();
        }
    }
    edits.grid(5, (15, 11), 2, 2, &[1, 2, 3, 4]).unwrap();
    let data = edits.write_uncompressed_grid(5).unwrap();
    let mut reader = GridReader::parse(&data).unwrap();
    let expected = reader.component_descriptions().unwrap();
    assert_eq!(
        expected,
        ImageIndex::parse(&data)
            .unwrap()
            .component_descriptions(5)
            .unwrap()
    );
    for id in 1..=2 {
        let d = expected.get(id).unwrap();
        assert_eq!(
            d.format,
            if id == 1 {
                SampleFormat::Float
            } else {
                SampleFormat::Unsigned
            }
        );
        assert_eq!((d.width, d.height), (15, 11));
    }
    for row in 0..2 {
        for col in 0..2 {
            let mut tile = reader.decode_tile(col, row).unwrap();
            assert_eq!(tile.component_mut(1).unwrap().stride, 32);
            let first = (1 + row * 2 + col) * 100;
            assert_eq!(
                tile.component_mut(2).unwrap().get_u32(7, 5).unwrap(),
                first + 47
            );
            assert_eq!(&tile.planes[0][..4], &(first as f32 / 8.).to_le_bytes());
        }
    }
    let mut full = reader.decode().unwrap();
    assert_eq!(expected, full.component_descriptions().unwrap());
    assert_eq!(full.component_mut(2).unwrap().stride, 60);
    for y in 0..11 {
        for x in 0..15 {
            let n = (1 + (y / 6) * 2 + x / 8) * 100 + (y % 6) * 8 + x % 8;
            let offset = (y * 15 + x) as usize * 4;
            assert_eq!(
                &full.planes[0][offset..offset + 4],
                &(n as f32 / 8.).to_le_bytes()
            );
            assert_eq!(full.component_mut(2).unwrap().get_u32(x, y).unwrap(), n);
        }
    }
}

#[test]
fn p235_pair_rectangle_matches_chroma_phase_and_retries_a_failed_read() {
    use heif_core::ItemError;
    let (mut c, mut a) = fixture();
    c.layout.interleave = Interleave::TileComponent;
    c.layout.tile_align = 16;
    a.layout.columns = 3;
    a.layout.rows = 4;
    let data = c.encode_with_alpha_storage(&a, true, [None, None]).unwrap();
    let pair = AlphaReader::parse(&data).unwrap();
    assert!(pair.region(1, 0, 4, 8).is_err());
    assert!(pair.region(0, 1, 4, 8).is_err());
    assert!(pair.region(2, 0, u32::MAX, 1).is_err());
    assert!(pair.region(0, 0, 0, 1).is_err());
    let plan = pair.region(16, 8, 7, 5).unwrap();
    let bound = plan.required_bytes();
    // Four 18 x 10 YUV tiles, each split into three independently
    // padded components. Only the middle Alpha column is needed.
    let mut spans = Vec::new();
    plan.visit_ranges(|id, r| {
        spans.push((id, r));
        Ok(())
    })
    .unwrap();
    assert_eq!(spans.len(), 14);
    let [main, alpha] = pair.rasters();
    let sample = main.data.len() / 4;
    assert_eq!(
        bound,
        7 * 5 * 4 + 4 * 3 * 4 + sample + (18 * 10 + 2 * 9 * 5) * 2
    );
    assert_eq!(
        plan.decode_with(bound - 1, |_, _| unreachable!()),
        Err(ItemError::Limit)
    );
    assert_eq!(
        plan.decode_with(bound, |_, _| Ok(&[])),
        Err(ItemError::Truncated)
    );
    let mut get = |id, r| {
        Ok(if id == main.id {
            &main.data[r]
        } else {
            &alpha.data[r]
        })
    };
    for fail in 0..spans.len() {
        let mut at = 0;
        let attempt = plan.decode_with(bound, |id, r| {
            assert_eq!((id, &r), (spans[at].0, &spans[at].1));
            if at == fail {
                return Err(ItemError::Truncated);
            }
            at += 1;
            get(id, r)
        });
        assert_eq!(attempt, Err(ItemError::Truncated));
    }
    let out = plan.decode_with(bound, &mut get).unwrap();
    assert_eq!(out, plan.decode(bound).unwrap());
    let full = pair.decode().unwrap();
    for (i, dst) in out.planes.iter().enumerate() {
        let scale = if i == 1 || i == 2 { 2 } else { 1 };
        let (w, h) = out.layout.dimensions(i, 7, 5).unwrap();
        for y in 0..h {
            let start = ((8 / scale + y) * (36 / scale) + 16 / scale) * 2;
            assert_eq!(
                dst[(2 * y * w) as usize..(2 * (y + 1) * w) as usize],
                full.planes[i][start as usize..(start + 2 * w) as usize]
            );
        }
    }
}
