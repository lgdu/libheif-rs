// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{compare_item, single};
use heif_core::{
    GridTransform::*, ImageIndex, MaskImage, Region, RegionItem, RegionWriter,
    mux_image_with_transforms, mux_images,
};

fn group(regions: Vec<Region>) -> RegionItem {
    RegionItem {
        reference_size: (32, 16),
        regions,
    }
}

#[test]
fn ordered_masks_shared_annotations_and_reopen() {
    for av1 in [true, false] {
        let f = single(av1, 1, 64, 64);
        let second = single(av1, 1, 128, 64);
        let src = mux_images(&[&f, &second, &f], 1).unwrap();
        let mut w = RegionWriter::new(&src).unwrap();
        let mask = MaskImage {
            width: 3,
            height: 2,
            bits: 16,
            bytes: (0..12).collect(),
        };
        let id = w.add_mask(mask.clone()).unwrap();
        let a = w
            .add_regions(
                &[1, 2],
                &group(vec![
                    Region::ReferencedMask {
                        origin: (0, -3),
                        size: (0, 9),
                        item_id: id,
                    },
                    Region::Point((4, 7)),
                    Region::ReferencedMask {
                        origin: (1, 2),
                        size: (0, 0),
                        item_id: 3,
                    },
                    Region::ReferencedMask {
                        origin: (20, 30),
                        size: (10, 0),
                        item_id: id,
                    },
                ]),
            )
            .unwrap();
        let data = w.write().unwrap();
        let mut edit = RegionWriter::new(&data).unwrap();
        let extra = group(vec![Region::Point((-32768, 32767))]);
        let b = edit.add_regions(&[1], &extra).unwrap();
        let data = edit.write().unwrap();
        let index = ImageIndex::parse(&data).unwrap();
        assert_eq!(
            index.top_level_images().map(|i| i.id).collect::<Vec<_>>(),
            [1, 2]
        );
        compare_item(&index, 1, &f);
        compare_item(&index, 2, &second);
        assert_eq!(index.region_item_ids(1).collect::<Vec<_>>(), [a, b]);
        assert_eq!(index.region_item_ids(2).collect::<Vec<_>>(), [a]);
        assert_eq!(index.region_item(b).unwrap(), extra);
        let r = index.region_item(a).unwrap().regions;
        assert_eq!(index.region_mask(&r[0]).unwrap(), mask);
        assert!(matches!(r[0], Region::ReferencedMask { size: (3, 9), .. }));
        assert!(matches!(
            r[2],
            Region::ReferencedMask {
                size: (64, 64),
                item_id: 3,
                ..
            }
        ));
        assert!(matches!(r[3], Region::ReferencedMask { size: (10, 2), .. }));
        assert!(index.region_mask(&r[2]).is_err());
        assert_eq!(
            index.region_transform(2, (32, 16)).unwrap().point((7, 3)),
            (28., 12.)
        );
    }
}

#[test]
fn transformed_points_follow_pixels_in_property_order() {
    let src = single(true, 1, 64, 48);
    let crop = Crop {
        left: 4,
        top: 6,
        width: 40,
        height: 38,
    };
    for (ops, p, legacy, center) in [
        (
            [crop, Rotate(1), Mirror(1)],
            (31., 29.),
            (22., 29.),
            (30., 28.5),
        ),
        ([Mirror(1), Rotate(1), crop], (8., 8.), (17., 8.), (9., 8.5)),
    ] {
        let bytes = mux_image_with_transforms(&src, None, false, &ops).unwrap();
        let index = ImageIndex::parse(&bytes).unwrap();
        let t = index.region_transform(1, (32, 16)).unwrap();
        assert_eq!(t.point((7, 4)), p);
        let centered = index.region_pixel_center_transform(1, (32, 16)).unwrap();
        assert_eq!(centered.point((7, 4)), center);
        assert_eq!(centered.extent((3, 4)), t.extent((3, 4)));
        assert_eq!(centered.display_size(), t.display_size());
        assert!(index.region_pixel_center_transform(1, (32, 0)).is_err());
        assert_eq!(
            index
                .libheif_region_transform(1, (32, 16))
                .unwrap()
                .point((7, 4)),
            legacy
        );
        assert!(index.region_transform(1, (0, 1)).is_err());
        assert!(index.region_transform(u32::MAX, (32, 16)).is_err());
        let identity = index.libheif_region_transform(u32::MAX, (32, 16)).unwrap();
        assert_eq!(identity.point((-7, 4)), (-7., 4.));
        assert_eq!(identity.extent((5, 28)), (5., 28.));
        assert!(index.libheif_region_transform(u32::MAX, (0, 16)).is_err());
    }
}

#[test]
fn inline_msb_no_row_padding_and_invalid_inputs() {
    let mask = MaskImage {
        width: 3,
        height: 2,
        bits: 8,
        bytes: vec![127, 128, 255, 254, 0, 128],
    };
    let packed = Region::inline_mask((1, -1), (5, 3), &mask).unwrap();
    assert_eq!(
        packed,
        Region::InlineMask {
            origin: (1, -1),
            size: (5, 3),
            data: vec![0x65, 0]
        }
    );
    assert_eq!(
        packed.expand_inline_mask().unwrap().bytes,
        [0, 255, 255, 0, 0, 255, 0, 255, 0, 0, 0, 0, 0, 0, 0]
    );
    assert_eq!(
        Region::inline_mask((0, 0), (2, 1), &mask)
            .unwrap()
            .expand_inline_mask()
            .unwrap()
            .bytes,
        [0, 255]
    );
    let src = single(false, 1, 64, 64);
    let mut writer = RegionWriter::new(&src).unwrap();
    for invalid in [
        vec![],
        vec![Region::Point((2, 3)); 256],
        vec![Region::Polygon(vec![(1, 2); 2])],
        vec![Region::Polyline(vec![(1, 2)])],
        vec![Region::InlineMask {
            origin: (0, 0),
            size: (9, 1),
            data: vec![1],
        }],
        vec![Region::ReferencedMask {
            origin: (0, 0),
            size: (1, 1),
            item_id: 1,
        }],
        vec![Region::ReferencedMask {
            origin: (0, 0),
            size: (1, 1),
            item_id: 2,
        }],
    ] {
        assert!(writer.add_regions(&[1], &group(invalid)).is_err())
    }
    let mut item = group(vec![
        packed,
        Region::Ellipse {
            center: (-32769, 70000),
            radii: (1, 70001),
        },
    ]);
    item.reference_size = (70000, 80000);
    assert_eq!(writer.add_regions(&[1], &item).unwrap(), 2);
    let output = writer.write().unwrap();
    assert_eq!(
        ImageIndex::parse(&output).unwrap().region_item(2).unwrap(),
        item
    );
}

// Equivalent data and geometry assertions from libheif v1.23.7 tests/region.cc.
// The Rust API uses typed vectors instead of pointer/count arguments.
#[test]
fn upstream_geometry_and_empty_file() {
    use Region::*;
    let file = single(true, 1, 1280, 1024);
    assert_eq!(
        ImageIndex::parse(&file).unwrap().region_item_ids(1).count(),
        0
    );
    let mut writer = RegionWriter::new(&file).unwrap();
    let groups = [
        vec![
            Point((100, 200)),
            Rectangle {
                origin: (150, 250),
                size: (30, 50),
            },
            Polyline(vec![(10, 20), (15, 20), (15, 50)]),
        ],
        vec![
            Ellipse {
                center: (350, 450),
                radii: (60, 80),
            },
            Point((360, 460)),
            Rectangle {
                origin: (370, 420),
                size: (10, 16),
            },
            Polygon(vec![(100, 120), (115, 120), (125, 150)]),
        ],
    ]
    .map(|regions| RegionItem {
        reference_size: (1280, 1024),
        regions,
    });
    for item in &groups {
        writer.add_regions(&[1], item).unwrap();
    }
    let out = writer.write().unwrap();
    let idx = ImageIndex::parse(&out).unwrap();
    assert_eq!(idx.region_item_ids(1).take(1).collect::<Vec<_>>(), [2]);
    assert_eq!(idx.region_item_ids(1).collect::<Vec<_>>(), [2, 3]);
    for (id, expected) in [2, 3].into_iter().zip(groups) {
        assert_eq!(idx.region_item(id).unwrap(), expected)
    }
}

#[test]
fn upstream_referenced_mask() {
    let file = single(false, 1, 1280, 1024);
    let mut w = RegionWriter::new(&file).unwrap();
    let mut m = MaskImage {
        width: 128,
        height: 64,
        bits: 8,
        bytes: vec![0; 8192],
    };
    m.bytes[0] = 255;
    m.bytes[8191] = 254;
    let id = w.add_mask(m.clone()).unwrap();
    let r = group(vec![Region::ReferencedMask {
        origin: (200, 140),
        size: (128, 64),
        item_id: id,
    }]);
    let id = w.add_regions(&[1], &r).unwrap();
    let data = w.write().unwrap();
    let idx = ImageIndex::parse(&data).unwrap();
    let read = idx.region_item(id).unwrap();
    assert_eq!(read, r);
    assert_eq!(idx.region_mask(&read.regions[0]).unwrap(), m);
}

#[test]
fn upstream_inline_data_image_and_following_regions() {
    use Region::*;
    let mut data = vec![0; 24];
    for (i, b) in [(0, 128), (2, 127), (10, 62), (18, 29), (23, 1)] {
        data[i] = b
    }
    let mut image = MaskImage {
        width: 64,
        height: 3,
        bits: 8,
        bytes: vec![0; 192],
    };
    image.bytes[0] = 130;
    image.bytes[17..24].fill(129);
    image.bytes[82..87].fill(134);
    for i in [147, 148, 149, 151, 191] {
        image.bytes[i] = 129
    }
    let m = InlineMask {
        origin: (20, 50),
        size: (64, 3),
        data,
    };
    let from_image = Region::inline_mask((20, 50), (64, 3), &image).unwrap();
    assert_eq!(from_image, m);
    let file = single(false, 1, 1280, 1024);
    let mut writer = RegionWriter::new(&file).unwrap();
    let a = group(vec![
        m.clone(),
        Rectangle {
            origin: (370, 420),
            size: (10, 16),
        },
        Point((11, 22)),
        from_image,
    ]);
    let id = writer.add_regions(&[1], &a).unwrap();
    let data = writer.write().unwrap();
    let index = ImageIndex::parse(&data).unwrap();
    let result = index.region_item(id).unwrap();
    assert_eq!(a, result);
    for b in &mut image.bytes {
        *b = if *b == 0 { 0 } else { 255 }
    }
    assert_eq!(index.region_mask(&result.regions[0]).unwrap(), image);
    let mut big = MaskImage {
        width: 64,
        height: 64,
        bits: 8,
        bytes: vec![0; 4096],
    };
    for i in [0, 7, 64, 10, 128] {
        big.bytes[i] = 128
    }
    assert_eq!(
        Region::inline_mask((20, 50), (8, 2), &big).unwrap(),
        InlineMask {
            origin: (20, 50),
            size: (8, 2),
            data: vec![129, 128]
        }
    );
}

#[test]
fn upstream_invalid_lengths_do_not_advance_ids() {
    use Region::*;
    let file = single(true, 1, 1280, 1024);
    let mut w = RegionWriter::new(&file).unwrap();
    let mask = |size, data| InlineMask {
        origin: (20, 50),
        size,
        data,
    };
    for (size, len) in [
        ((64, 3), 1),
        ((64, 3), 23),
        ((0, 3), 24),
        ((64, 0), 24),
        ((64, 3), 32),
    ] {
        assert!(
            w.add_regions(&[1], &group(vec![mask(size, vec![0; len])]))
                .is_err()
        );
    }
    for len in 0..3 {
        assert!(
            w.add_regions(&[1], &group(vec![Polygon(vec![(1, 1); len])]))
                .is_err()
        );
        if len < 2 {
            assert!(
                w.add_regions(&[1], &group(vec![Polyline(vec![(1, 1); len])]))
                    .is_err()
            );
        }
    }
    let mut data = vec![0; 24];
    data[0] = 128;
    data[23] = 1;
    let r = group(vec![
        mask((64, 3), data),
        mask((64, 3), vec![170; 24]),
        Point((5, 7)),
    ]);
    assert_eq!(w.add_regions(&[1], &r).unwrap(), 2);
    let bytes = w.write().unwrap();
    let read = ImageIndex::parse(&bytes).unwrap().region_item(2).unwrap();
    assert_eq!(read, r);
    let p = read.regions[0].expand_inline_mask().unwrap().bytes;
    assert_eq!((p[0], p[1], p[190], p[191]), (255, 0, 0, 255));
}

#[test]
fn raw_mask_applies_only_its_own_rotation() {
    let photo = single(true, 1, 64, 64);
    let file = mux_image_with_transforms(&photo, None, false, &[Rotate(1)]).unwrap();
    let mut w = RegionWriter::new(&file).unwrap();
    let m = MaskImage {
        width: 3,
        height: 2,
        bits: 8,
        bytes: vec![1, 2, 3, 4, 5, 6],
    };
    let id = w.add_mask(m.clone()).unwrap();
    w.add_regions(
        &[1],
        &group(vec![Region::ReferencedMask {
            origin: (0, 0),
            size: (0, 0),
            item_id: id,
        }]),
    )
    .unwrap();
    let mut bytes = w.write().unwrap();
    assert_eq!(
        ImageIndex::parse(&bytes).unwrap().mask_image(id).unwrap(),
        m
    );
    // Replace only the mask's optional pixi association with the photo's irot.
    let first = bytes.windows(4).position(|w| w == b"ipma").unwrap() + 12;
    let second = first + 3 + usize::from(bytes[first + 2]);
    assert_eq!(bytes[second..second + 3], [0, 2, 3]);
    bytes[second + 5] = bytes[second - 1];
    let mask = ImageIndex::parse(&bytes).unwrap().mask_image(id).unwrap();
    assert_eq!((mask.width, mask.height), (2, 3));
    assert_eq!(mask.bytes, [3, 6, 2, 5, 1, 4]);
    let depth = bytes.windows(4).position(|w| w == b"mskC").unwrap() + 8;
    bytes[depth] = 16;
    assert!(ImageIndex::parse(&bytes).unwrap().mask_image(id).is_err());
}

#[cfg(feature = "compression")]
#[test]
fn replace_inline_and_referenced_masks_in_order() {
    use Region::*;
    use heif_core::MaskCompression::Deflate;
    let a = single(false, 1, 64, 64);
    let mut w = RegionWriter::new(&a).unwrap();
    let item = |id| ReferencedMask {
        origin: (3, 4),
        size: (3, 2),
        item_id: id,
    };
    let mut add = |v| {
        w.add_mask(MaskImage {
            width: 3,
            height: 2,
            bits: 8,
            bytes: vec![v; 6],
        })
        .unwrap()
    };
    let (m, n) = (add(17), add(83));
    let k = w.add_regions(&[1], &group(vec![item(m)])).unwrap();
    let file = w.write().unwrap();
    let mut w = RegionWriter::new(&file).unwrap();
    let binary = InlineMask {
        origin: (-1, 3),
        size: (9, 3),
        data: vec![0xde, 0xad, 0x55, 0x80],
    };
    let want = group(vec![
        item(n),
        binary.clone(),
        Point((1, 2)),
        binary,
        item(m),
    ]);
    w.replace_regions(k, &want, Deflate).unwrap();
    let file = w.write().unwrap();
    let index = ImageIndex::parse(&file).unwrap();
    assert_eq!(index.region_item_ids(1).collect::<Vec<_>>(), [k]);
    assert_eq!(index.region_item(k).unwrap(), want);
    assert_eq!(index.region_mask(&want.regions[0]).unwrap().bytes, [83; 6]);
}

#[test]
fn imported_mask_graph_remaps_shared_nodes_across_codecs() {
    use heif_core::{DerivedItem::*, mux_derived};
    for av1 in [true, false] {
        let a = single(av1, 1, 64, 64);
        let b = single(!av1, 1, 64, 64);
        let source = mux_derived(&[
            Identity {
                input: 2,
                transforms: &[Rotate(1)],
            },
            Grid {
                size: (128, 64),
                inputs: &[3, 3],
                transforms: &[],
            },
            Coded(&b),
        ])
        .unwrap();
        let mut w = RegionWriter::new(&a).unwrap();
        assert!(w.add_encoded_mask(&source[..10]).is_err());
        let id = w.add_encoded_mask(&source).unwrap();
        assert_eq!(id, 2);
        w.add_regions(
            &[1],
            &group(vec![Region::ReferencedMask {
                origin: (0, 0),
                size: (0, 0),
                item_id: id,
            }]),
        )
        .unwrap();
        let file = w.write().unwrap();
        let idx = ImageIndex::parse(&file).unwrap();
        assert_eq!(
            idx.mask_codec(id).unwrap(),
            if av1 { *b"hvc1" } else { *b"av01" }
        );
        let graph = idx.derived_image(id).unwrap();
        assert_eq!(graph.nodes().len(), 3);
        assert_eq!(graph.node(3).unwrap().inputs, [4, 4]);
        assert_eq!(idx.top_level_images().count(), 1);
        assert!(idx.mask_codec(1).is_err());
    }
}

#[test]
fn metadata_blocks_keep_loaded_pictures_and_text_references() {
    for av1 in [true, false] {
        let source = single(av1, 1, 64, 64);
        let mut initial = RegionWriter::new(&source).unwrap();
        let text = heif_core::TextItem {
            content_type: "text/plain".into(),
            text: "你好".into(),
            language: Some("zh".into()),
        };
        let caption = initial.add_text(&[1], &text).unwrap();
        let with_caption = initial.write().unwrap();
        let mut writer = RegionWriter::new(&with_caption).unwrap();
        let payload = [0, 1, 255, 42, 0];
        assert!(
            writer
                .add_metadata_block(caption, *b"mime", b"text/plain", b"", payload.to_vec())
                .is_err()
        );
        assert!(
            writer
                .add_metadata_block(1, *b"mime", b"a\0b", b"", payload.to_vec())
                .is_err()
        );
        let binary = writer
            .add_metadata_block(
                1,
                *b"mime",
                b"application/octet-stream",
                b"",
                payload.to_vec(),
            )
            .unwrap();
        let uri = writer
            .add_metadata_block(1, *b"uri ", b"urn:camera:descriptions", b"", vec![8])
            .unwrap();
        assert_eq!((caption, binary, uri), (2, 3, 4));
        let file = writer.write().unwrap();
        let index = ImageIndex::parse(&file).unwrap();
        compare_item(&index, 1, &source);
        assert_eq!(index.text_item(caption).unwrap(), text);
        assert_eq!(index.text_item_ids(1).collect::<Vec<_>>(), [caption]);
        assert_eq!(index.raw_item_data(binary, 5).unwrap().as_ref(), payload);
        assert_eq!(index.raw_item_data(uri, 1).unwrap().as_ref(), [8]);
        for id in [binary, uri] {
            assert!(
                index
                    .references()
                    .any(|r| r.from == id && r.to == 1 && &r.kind == b"cdsc")
            );
        }
    }
}

#[test]
fn directory_write_retries_short_writes_without_consuming_edits() {
    #[derive(Default)]
    struct Short {
        output: Vec<u8>,
        stop: usize,
    }
    impl std::io::Write for Short {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            let n = bytes.len().min(3).min(self.stop - self.output.len());
            self.output.extend_from_slice(&bytes[..n]);
            Ok(n)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    for av1 in [false, true] {
        let single = single(av1, 1, 64, 64);
        let source = mux_images(&[&single, &single], 1).unwrap();
        let mut edit = RegionWriter::preserving_media(&source, 1 << 20).unwrap();
        edit.set_primary_image(2).unwrap();
        edit.set_display_property(2, *b"clli", &[0, 1, 0, 2])
            .unwrap();
        edit.set_display_property(2, *b"clli", &[0, 3, 0, 4])
            .unwrap();
        assert!(edit.set_display_property(2, *b"pasp", &[0; 8]).is_err());
        let mut sink = Short {
            stop: 11,
            ..Short::default()
        };
        assert_eq!(
            edit.write_to(&mut sink).unwrap_err().kind(),
            std::io::ErrorKind::WriteZero
        );
        assert_eq!(sink.output.len(), 11);
        sink.output.clear();
        sink.stop = usize::MAX;
        edit.write_to(&mut sink).unwrap();
        assert_eq!(sink.output, edit.write().unwrap());
        let index = ImageIndex::parse(&sink.output).unwrap();
        assert_eq!(index.primary().unwrap().id, 2);
        for i in [1, 2] {
            let fields: Vec<_> = index
                .associated_properties(i)
                .unwrap()
                .into_iter()
                .filter(|p| &p.kind == b"clli")
                .map(|p| p.payload)
                .collect();
            if i == 1 {
                assert!(fields.is_empty());
            } else {
                assert_eq!(fields, [&[0u8, 3, 0, 4][..]]);
            }
        }
        index.validate_item_extents(sink.output.len()).unwrap();
        assert!(index.validate_item_extents(1).is_err());
    }
}

fn insert_directory_boxes(data: Vec<u8>, boxes: &[u8]) -> Vec<u8> {
    append_boxes(data, boxes, &[b"meta"])
}

fn append_boxes(mut data: Vec<u8>, boxes: &[u8], parents: &[&[u8; 4]]) -> Vec<u8> {
    let mut offsets = Vec::new();
    ImageIndex::parse(&data)
        .unwrap()
        .visit_extents(|_, _, method, _, _, _, field| {
            assert_eq!((method, field.len()), (0, 4));
            offsets.push(field.as_ptr() as usize - data.as_ptr() as usize);
            Ok(())
        })
        .unwrap();
    offsets.extend(parents.iter().map(|tag| super::offset(&data, tag) - 8));
    let size = *offsets.last().unwrap();
    let end = size + u32::from_be_bytes(data[size..size + 4].try_into().unwrap()) as usize;
    for at in offsets {
        let field = &mut data[at..at + 4];
        let n = u32::from_be_bytes(field.try_into().unwrap());
        field.copy_from_slice(&(n + boxes.len() as u32).to_be_bytes());
    }
    data.splice(end..end, boxes.iter().copied());
    data
}

#[test]
fn preserve_local_data_information_but_do_not_follow_external_references() {
    let dinf = b"\0\0\0\x24dinf\0\0\0\x1cdref\0\0\0\0\0\0\0\x01\0\0\0\x0curl \0\0\0\x01";
    for av1 in [true, false] {
        let image = single(av1, 1, 64, 64);
        let input = insert_directory_boxes(image.clone(), dinf);
        let mut w = RegionWriter::preserving_media(&input, 1 << 20).unwrap();
        w.add_compatible_brand(*b"test").unwrap();
        let id = w
            .add_metadata_block(1, *b"test", b"", b"", vec![7, 8])
            .unwrap();
        let output = w.write_with_item_ids(&[(1, 31), (id, 32)]).unwrap();
        assert!(output.windows(dinf.len()).any(|s| s == dinf));
        let dst = ImageIndex::parse(&output).unwrap();
        assert_eq!(dst.primary().unwrap().id, 31);
        assert_eq!(dst.raw_item_data(32, 10).unwrap().as_ref(), &[7, 8]);
        assert_eq!(
            dst.raw_item_data(31, 4096).unwrap(),
            ImageIndex::parse(&image)
                .unwrap()
                .raw_item_data(1, 4096)
                .unwrap()
        );
        for (at, value) in [
            (8, 1),
            (16, 1),
            (23, 0),
            (23, 2),
            (28, b'X'),
            (35, 0),
            (35, 3),
        ] {
            let mut changed = *dinf;
            changed[at] = value;
            let external = insert_directory_boxes(image.clone(), &changed);
            assert!(RegionWriter::preserving_media(&external, 1 << 20).is_err());
        }
        let duplicate = insert_directory_boxes(input, dinf);
        assert!(RegionWriter::preserving_media(&duplicate, 1 << 20).is_err());
    }
}

#[test]
fn directory_edits_reserve_opaque_group_members_without_rebinding_them() {
    // Item 1 is present. The second member is unresolved. Neither it nor
    // the group number may be allocated to a newly attached item.
    let mut group =
        *b"\0\0\0\x24grpl\0\0\0\x1cster\0\0\0\0\0\0\0\x02\0\0\0\x02\0\0\0\x01\0\0\0\x03";
    for kind in [b"ster", b"tsyn", b"zzzz"] {
        group[12..16].copy_from_slice(kind);
        let input = insert_directory_boxes(single(true, 1, 64, 64), &group);
        assert!(RegionWriter::new(&input).is_err());
        let mut edit = RegionWriter::preserving_media(&input, 1 << 20).unwrap();
        edit.add_compatible_brand(*b"test").unwrap();
        let id = edit
            .add_metadata_block(1, *b"test", b"", b"", vec![9])
            .unwrap();
        assert_eq!(id, 4);
        assert!(edit.write_with_item_ids(&[(1, 3)]).is_err());
        let output = edit.write().unwrap();
        assert!(output.windows(group.len()).any(|s| s == group));
        let idx = ImageIndex::parse(&output).unwrap();
        assert!(idx.item(2).is_none() && idx.item(3).is_none());
        assert_eq!(idx.raw_item_data(4, 10).unwrap().as_ref(), &[9]);
        for (at, value) in [(23, 0), (27, 3), (35, 0), (35, 1)] {
            let mut bad = group;
            bad[at] = value;
            let rejected = insert_directory_boxes(single(true, 1, 64, 64), &bad);
            assert!(RegionWriter::preserving_media(&rejected, 1 << 20).is_err());
        }
    }
}

#[test]
fn directory_edits_keep_stereo_and_wide_group_properties() {
    let photo = single(false, 1, 64, 64);
    let pair = mux_images(&[&photo, &photo], 1).unwrap();
    for (kind, id) in [(b"ster", 3u32), (b"altr", 0x10003)] {
        let mut group =
            *b"\0\0\0\x24grpl\0\0\0\x1cster\0\0\0\0\0\0\0\x03\0\0\0\x02\0\0\0\x01\0\0\0\x02";
        group[12..16].copy_from_slice(kind);
        group[20..24].copy_from_slice(&id.to_be_bytes());
        let with_groups = insert_directory_boxes(pair.clone(), &group);
        let mut owner = *b"\0\0\0\x16ipma\x01\0\0\0\0\0\0\x01\0\0\0\x03\x01\x81";
        owner[16..20].copy_from_slice(&id.to_be_bytes());
        let input = append_boxes(with_groups.clone(), &owner, &[b"meta", b"iprp"]);
        let mut edit = RegionWriter::preserving_media(&input, 1 << 20).unwrap();
        edit.add_compatible_brand(*b"test").unwrap();
        let output = if kind == b"altr" {
            edit.write_with_item_ids(&[(1, 10)]).unwrap()
        } else {
            edit.write().unwrap()
        };
        let start = super::offset(&output, b"ipma");
        let size = u32::from_be_bytes(output[start - 8..start - 4].try_into().unwrap()) as usize;
        let ipma = &output[start..start + size - 8];
        let wide = id > 65535;
        assert_eq!(ipma[0], u8::from(wide));
        assert_eq!(&ipma[4..8], &3u32.to_be_bytes());
        assert!(ipma.ends_with(&owner[if wide { 16 } else { 18 }..]));
        assert!(ImageIndex::parse(&output).unwrap().item(id).is_none());
        // An undeclared group is not a property owner.
        owner[19] = 4;
        let bad = append_boxes(with_groups, &owner, &[b"meta", b"iprp"]);
        assert!(
            RegionWriter::preserving_media(&bad, 1 << 20)
                .and_then(|w| w.write())
                .is_err()
        );
    }
}

#[test]
fn detach_only_the_requested_owner_and_keep_other_packets() {
    for av1 in [true, false] {
        let image = single(av1, 1, 64, 64);
        let source = mux_images(&[&image, &image], 1).unwrap();
        for preserve in [true, false] {
            let open = |bytes| {
                if preserve {
                    RegionWriter::preserving_media(bytes, 1 << 20)
                } else {
                    RegionWriter::new(bytes)
                }
                .unwrap()
            };
            let mut w = open(&source);
            let first = w
                .add_metadata_block(
                    1,
                    *b"mime",
                    b"application/rdf+xml",
                    b"",
                    b"XMP-DELETE-TEST".to_vec(),
                )
                .unwrap();
            let second = w
                .add_metadata_block(1, *b"Exif", b"", b"", b"EXIF-IS-KEPT".to_vec())
                .unwrap();
            let file = w.write().unwrap();
            let file = open(&file)
                .write_with_property(first, *b"test", b"exclusive", false)
                .unwrap();
            assert!(open(&file).write_without_metadata_block(2, first).is_err());
            assert!(open(&file).write_without_metadata_block(1, 2).is_err());
            let incoming = open(&file)
                .write_with_reference(*b"test", second, &[first])
                .unwrap();
            assert!(
                open(&incoming)
                    .write_without_metadata_block(1, first)
                    .is_err()
            );
            let duplicate = open(&file)
                .write_with_reference(*b"cdsc", first, &[1])
                .unwrap();
            assert!(
                open(&duplicate)
                    .write_without_metadata_block(1, first)
                    .is_err()
            );
            let shared = open(&file)
                .write_with_reference(*b"cdsc", first, &[2])
                .unwrap();
            let once = open(&shared)
                .write_without_metadata_block(1, first)
                .unwrap();
            let idx = ImageIndex::parse(&once).unwrap();
            assert_eq!(
                idx.raw_item_data(first, 15).unwrap().as_ref(),
                b"XMP-DELETE-TEST"
            );
            assert_eq!(
                idx.references()
                    .filter(|e| e.from == first)
                    .map(|e| e.to)
                    .collect::<Vec<_>>(),
                [2]
            );
            assert!(open(&once).write_without_metadata_block(1, first).is_err());
            let twice = open(&once).write_without_metadata_block(2, first).unwrap();
            let idx = ImageIndex::parse(&twice).unwrap();
            assert!(idx.item(first).is_none());
            assert!(idx.references().all(|r| r.from != first && r.to != first));
            assert_eq!(
                idx.raw_item_data(second, 12).unwrap().as_ref(),
                b"EXIF-IS-KEPT"
            );
            assert!(!twice.windows(15).any(|b| b == b"XMP-DELETE-TEST"));
            assert!(!twice.windows(9).any(|b| b == b"exclusive"));
            idx.validate_item_extents(1 << 20).unwrap();
            for id in [1, 2] {
                compare_item(&idx, id, &image);
            }
            assert!(ImageIndex::parse(&shared).unwrap().item(first).is_some());
        }
    }
}

#[test]
fn repeated_metadata_edits_stop_growing_and_retain_vendor_padding() {
    for av1 in [true, false] {
        let mut original = single(av1, 1, 64, 64);
        original.extend_from_slice(b"\0\0\0\x0efreevendor");
        let mut file = original.clone();
        let mut first = None;
        for _ in 0..4 {
            let mut edit = RegionWriter::preserving_media(&file, 1 << 20).unwrap();
            let id = edit
                .add_metadata_block(1, *b"mime", b"text/plain", b"", vec![72; 42])
                .unwrap();
            let added = edit.write().unwrap();
            file = RegionWriter::preserving_media(&added, 1 << 20)
                .unwrap()
                .write_without_metadata_block(1, id)
                .unwrap();
            assert!(file.ends_with(b"\0\0\0\x0efreevendor"));
            compare_item(&ImageIndex::parse(&file).unwrap(), 1, &original);
            assert_eq!(&file, first.get_or_insert_with(|| file.clone()));
        }
    }
}
