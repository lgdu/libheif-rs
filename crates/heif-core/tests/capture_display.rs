// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_core::{
    BoxView, CameraCalibration, CameraIntrinsics,
    GridTransform::{Crop, Mirror, Rotate},
    ItemError,
    uncompressed::{
        BayerPattern, Component, Image, Interleave, Layout, RasterTransform, Sampling, Site,
        UnciEncodingOptions, UnciParameters, kind,
    },
};

#[test]
fn crop_orientation_association_order_and_pixel_centres() {
    let mut raw = Layout::mono(16).blank(6, 4).unwrap();
    raw.planes[0] = (0..24u16).flat_map(u16::to_le_bytes).collect();
    let t = RasterTransform::new(
        (6, 4),
        &[
            Rotate(1),
            Crop {
                left: 1,
                top: 2,
                width: 3,
                height: 2,
            },
            Mirror(1),
        ],
    )
    .unwrap();
    assert_eq!(t.display_size(), (3, 2));
    let result = raw.clone().into_display(t).unwrap();
    assert_eq!(
        result.planes[0],
        [21u16, 15, 9, 20, 14, 8]
            .into_iter()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>()
    );
    for angle in 0..4 {
        for axis in 0..2 {
            let t = RasterTransform::new((6, 4), &[Mirror(axis), Rotate(angle)]).unwrap();
            let result = raw.clone().into_display(t).unwrap();
            for y in 0..4u32 {
                for x in 0..6u32 {
                    let (u, v) = t.display(x, y);
                    assert_eq!(t.original(u as u32, v as u32), (i64::from(x), i64::from(y)));
                    let i = (u as usize + v as usize * result.width as usize) * 2;
                    assert_eq!(result.planes[0][i], (y * 6 + x) as u8);
                }
            }
        }
    }
    let t = RasterTransform::new((5, 4), &[]).unwrap();
    assert!(raw.into_display(t).is_err());
}

#[test]
fn chroma_cells_follow_rotated_and_cropped_canvas() {
    let mut yuv = Layout::yuv(8, Sampling::Yuv422).blank(4, 2).unwrap();
    yuv.planes[1] = vec![1, 2, 3, 4];
    let op = RasterTransform::new((4, 2), &[Rotate(1)]).unwrap();
    let out = yuv.into_display(op).unwrap();
    assert_eq!(out.layout.sampling, Sampling::Full);
    assert_eq!(out.planes[1], [2, 4, 2, 4, 1, 3, 1, 3]);
    let mut yuv = Layout::yuv(8, Sampling::Yuv420).blank(4, 4).unwrap();
    yuv.planes[1] = vec![1, 2, 3, 4];
    let op = RasterTransform::new((4, 4), &[Rotate(1)]).unwrap();
    let out = yuv.clone().into_display(op).unwrap();
    assert_eq!(out.layout.sampling, Sampling::Yuv420);
    assert_eq!(out.planes[1], [2, 4, 1, 3]);
    let op = RasterTransform::new(
        (4, 4),
        &[Crop {
            left: 1,
            top: 1,
            width: 2,
            height: 2,
        }],
    )
    .unwrap();
    assert_eq!(yuv.into_display(op).unwrap().planes[1], [1, 2, 3, 4]);
}

#[test]
fn exact_calibration_retains_uuid_and_pose_or_explicitly_refuses() {
    let mut value = 0x22cc04c7_d6d9_4e07_9d90_4eb6ecbaf3a3_u128
        .to_be_bytes()
        .to_vec();
    let k = CameraIntrinsics {
        focal_length_x: 0.5,
        focal_length_y: None,
        principal_point_x: 0.375,
        principal_point_y: 0.5,
        skew: 0.,
    };
    value.extend(k.to_cmin().unwrap());
    let pose = [0, 0, 0, 1, 0, 0, 0, 9];
    let original = CameraCalibration::from_properties(&[
        BoxView {
            kind: *b"uuid",
            payload: &value,
            payload_offset: 0,
        },
        BoxView {
            kind: *b"cmex",
            payload: &pose,
            payload_offset: 0,
        },
    ])
    .unwrap();
    let ops = [
        Crop {
            left: 2,
            top: 1,
            width: 4,
            height: 2,
        },
        Mirror(1),
    ];
    let t = RasterTransform::new((8, 4), &ops).unwrap();
    let edited = original.transformed(t).unwrap();
    let (name, data) = &edited.properties()[0];
    assert_eq!(name, b"uuid");
    assert_eq!(&data[..16], &value[..16]);
    assert_eq!(edited.properties()[1].1, pose);
    let result = CameraIntrinsics::from_cmin(&data[16..]).unwrap();
    assert_eq!(
        result.pixel_matrix(4, 2).unwrap(),
        k.projection((8, 4), &ops).unwrap().pixel_matrix()
    );
    assert_eq!(result.focal_length_y, Some(2.));
    assert_eq!(result.focal_length_x, -1.);
    for op in [
        Rotate(1),
        Crop {
            left: 0,
            top: 0,
            width: 3,
            height: 4,
        },
    ] {
        let t = RasterTransform::new((8, 4), &[op]).unwrap();
        assert!(matches!(
            original.transformed(t),
            Err(ItemError::Unsupported(_))
        ));
    }
    let p = RasterTransform::new((8, 4), &[Rotate(2)]).unwrap();
    let restored = original.transformed(p).unwrap().transformed(p).unwrap();
    let decoded = CameraIntrinsics::from_cmin(&restored.properties()[0].1[16..]).unwrap();
    assert_eq!(decoded, k);
}

fn bayer() -> Layout {
    let mut l = Layout::new(
        vec![Component::unsigned(kind::FILTER_ARRAY, 12)],
        Interleave::Component,
    );
    l.pattern = Some(BayerPattern {
        width: 2,
        height: 2,
        sites: [kind::RED, kind::GREEN, kind::GREEN, kind::BLUE]
            .into_iter()
            .enumerate()
            .map(|(n, kind)| Site {
                kind,
                gain_bits: (n as f32 + 1.).to_bits(),
            })
            .collect(),
    });
    l
}

#[test]
fn bayer_phase_even_for_a_one_pixel_crop() {
    let raw = bayer().blank(4, 4).unwrap();
    let map = RasterTransform::new(
        (4, 4),
        &[
            Crop {
                left: 1,
                top: 1,
                width: 1,
                height: 1,
            },
            Rotate(1),
        ],
    )
    .unwrap();
    let result = raw.into_display(map).unwrap();
    let p = result.layout.pattern.as_ref().unwrap();
    assert_eq!(
        p.sites
            .iter()
            .map(|s| f32::from_bits(s.gain_bits))
            .collect::<Vec<_>>(),
        [4., 2., 3., 1.]
    );
    assert_eq!(Image::decode(&result.encode().unwrap()).unwrap(), result);
}

#[test]
fn incremental_bayer_and_custom_component_snapshots() {
    let mut private = Component::unsigned(0x8000, 24);
    private.uri = Some("urn:test:custom".into());
    let custom = Layout::new(vec![private], Interleave::Component);
    #[cfg(feature = "compression")]
    let methods = [
        None,
        Some(heif_core::uncompressed::Compression::Zlib),
        Some(heif_core::uncompressed::Compression::Deflate),
        Some(heif_core::uncompressed::Compression::Brotli),
    ];
    #[cfg(not(feature = "compression"))]
    let methods = [None];
    for layout in [bayer(), custom] {
        for compression in methods {
            let mut tile = layout.blank(4, 2).unwrap();
            let params = UnciParameters {
                version: 1,
                image_width: 8,
                image_height: 4,
                tile_width: 4,
                tile_height: 2,
                compression,
            };
            let mut writer = UnciEncodingOptions::default()
                .add_empty(Some(params), &tile)
                .unwrap();
            let mut expected = tile.blank_tiled(2, 2).unwrap();
            for (i, (x, y)) in [(1, 1), (0, 0), (1, 0), (0, 1), (1, 1)]
                .into_iter()
                .enumerate()
            {
                tile.planes[0].fill(i as u8 + 1);
                writer.set_tile(x, y, &tile).unwrap();
                expected.set_tile(x, y, &tile).unwrap();
                let snapshot = writer.snapshot().unwrap();
                let item = heif_core::PrimaryItem::parse(&snapshot).unwrap();
                assert_eq!(item.decode_uncompressed_tile(x, y).unwrap(), tile);
                assert_eq!(Image::decode(&snapshot).unwrap(), expected);
                assert!(writer.set_tile(2, y, &tile).is_err());
                assert_eq!(writer.snapshot().unwrap(), snapshot);
            }
            let t = RasterTransform::new((8, 4), &[Mirror(0), Rotate(3)]).unwrap();
            let rendered = Image::decode(&writer.finish().unwrap())
                .unwrap()
                .into_display(t)
                .unwrap();
            assert_eq!(rendered.layout.components, layout.components);
            assert_eq!(
                Image::decode(&rendered.encode().unwrap()).unwrap(),
                rendered
            );
        }
    }
}

#[test]
fn odd_storage_tile_requires_local_bayer_phase() {
    let prototype = bayer().blank(3, 3).unwrap();
    let mut canvas = prototype.blank_tiled(2, 2).unwrap();
    let t = RasterTransform::new(
        (6, 6),
        &[Crop {
            left: 3,
            top: 3,
            width: 3,
            height: 3,
        }],
    )
    .unwrap();
    let mut local = canvas.clone().into_display(t).unwrap();
    local.planes[0].fill(7);
    assert_eq!(
        local.layout.pattern.as_ref().unwrap().sites[0].kind,
        kind::BLUE
    );
    assert!(canvas.set_tile(1, 1, &prototype).is_err());
    canvas.set_tile(1, 1, &local).unwrap();
    let verify = |bytes: Vec<u8>| {
        let item = heif_core::PrimaryItem::parse(&bytes).unwrap();
        assert_eq!(item.decode_uncompressed_tile(1, 1).unwrap(), local);
        assert_eq!(item.decode_uncompressed().unwrap(), canvas);
    };
    verify(canvas.encode().unwrap());
    #[cfg(feature = "compression")]
    verify(
        canvas
            .encode_compressed(
                heif_core::uncompressed::Compression::Zlib,
                heif_core::uncompressed::Units::Tile,
            )
            .unwrap(),
    );
}
