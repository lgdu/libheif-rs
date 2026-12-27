// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_core::{
    CameraIntrinsics, DepthCalibration, DepthRepresentation as Rep, DepthType, ItemError,
    StereoCalibration,
};

fn z(kind: DepthType) -> Rep {
    Rep {
        z_near: Some(0.25),
        z_far: Some(8.),
        ..Rep::new(kind)
    }
}
fn camera() -> CameraIntrinsics {
    CameraIntrinsics {
        focal_length_x: 0.75,
        focal_length_y: Some(1.5),
        principal_point_x: 0.5,
        principal_point_y: 0.5,
        skew: -0.25,
    }
}

#[test]
fn upstream_auxc_example_without_nal_trailing_bit() {
    // Example from libheif v1.23.7, codecs/hevc_boxes.cc.
    let data = [
        0, 0, 0, 17, 0, 0, 0, 13, 0x4e, 1, 177, 9, 0x35, 0x1e, 0x78, 0xc8, 1, 3, 0xc5, 0xd0, 0x20,
    ];
    let r = Rep::from_aux_subtype(&data).unwrap().unwrap();
    assert_eq!(r.kind, DepthType::UniformDisparity);
    assert_eq!(r.disparity_reference_view, Some(0));
    assert_eq!((r.d_min, r.d_max), (Some(0.548828125), Some(2.181640625)));
    assert_eq!(
        Rep::from_aux_subtype(&r.to_aux_subtype().unwrap()).unwrap(),
        Some(r)
    );
    for n in 1..data.len() {
        assert!(Rep::from_aux_subtype(&data[..n]).is_err());
    }
    let mut duplicate = data.to_vec();
    duplicate.extend_from_slice(&data[4..]);
    duplicate[3] = 34;
    assert!(Rep::from_aux_subtype(&duplicate).is_err());
    let mut other = duplicate.clone();
    other[10] = 5;
    assert!(Rep::from_aux_subtype(&other).unwrap().is_some());
    other[27] = 5;
    assert_eq!(Rep::from_aux_subtype(&other).unwrap(), None);
    for (i, v) in [
        (7, 50),
        (8, 0xff),
        (9, 0),
        (11, 8),
        (12, 0x30),
        (13, 0x7f),
        (20, 0x21),
    ] {
        let mut modified = data;
        modified[i] = v;
        assert!(Rep::from_aux_subtype(&modified).is_err(), "offset {i}");
    }
}

#[test]
fn optional_fields_signed_values_and_nonuniform_model() {
    for mask in 0..16 {
        let mut rep = Rep::new(DepthType::NonuniformDisparity);
        rep.nonlinear_model = (0..256).map(|i| i * i).collect();
        rep.z_near = (mask & 1 != 0).then_some(2f64.powi(-62));
        rep.z_far = (mask & 2 != 0).then_some(2f64.powi(95));
        rep.d_min = (mask & 4 != 0).then_some(-1.125);
        rep.d_max = (mask & 8 != 0).then_some(1. + 2f64.powi(-32));
        rep.disparity_reference_view = (mask & 12 != 0).then_some(300);
        let data = rep.to_aux_subtype().unwrap();
        assert_eq!(data[11], 255);
        assert_eq!(Rep::from_aux_subtype(&data).unwrap(), Some(rep.clone()));
        assert!(rep.distance(0, 8, None).is_err());
        rep.nonlinear_model.push(0);
        assert!(rep.to_aux_subtype().is_err());
    }
    let mut rep = Rep::new(DepthType::UniformDisparity);
    rep.d_min = Some(-1.);
    assert!(rep.to_aux_subtype().is_err());
    for v in [f64::INFINITY, f64::NAN, 2f64.powi(-64), 2f64.powi(96)] {
        let mut rep = z(DepthType::UniformZ);
        rep.z_far = Some(v);
        assert!(rep.to_aux_subtype().is_err());
    }
}

#[test]
fn endpoints_and_stereo_units_are_explicit() {
    let inverse = z(DepthType::UniformInverseZ);
    let linear = z(DepthType::UniformZ);
    let disparity = Rep {
        d_min: Some(-1.),
        d_max: Some(9.),
        disparity_reference_view: Some(0),
        ..Rep::new(DepthType::UniformDisparity)
    };
    let stereo = StereoCalibration {
        focal_length: 400.,
        baseline: 0.06,
        disparity_at_infinity: 1.,
    };
    for bits in [8, 10, 12, 16] {
        let last = ((1u32 << bits) - 1) as u16;
        assert_eq!(inverse.distance(0, bits, None), Ok(8.));
        assert_eq!(inverse.distance(last, bits, None), Ok(0.25));
        assert_eq!(linear.distance(0, bits, None), Ok(0.25));
        assert_eq!(linear.distance(last, bits, None), Ok(8.));
        assert_eq!(disparity.distance(last, bits, Some(stereo)), Ok(3.));
        assert!(disparity.distance(0, bits, Some(stereo)).is_err());
        assert!(disparity.distance(last, bits, None).is_err());
    }
    assert!(inverse.distance(256, 8, None).is_err());
    assert!(linear.distance(1, 0, None).is_err());
    assert!(linear.distance(1, 17, None).is_err());
    assert!(matches!(
        Rep::new(DepthType::UniformZ).distance(1, 8, None),
        Err(ItemError::Missing(_))
    ));
    for n in [-1., 0., 8., 10., f64::NAN] {
        let mut r = linear.clone();
        r.z_near = Some(n);
        assert!(r.distance(0, 8, None).is_err());
    }
}

#[test]
fn intrinsics_use_original_dimensions_and_do_not_assume_square_pixels() {
    let c = camera();
    assert_eq!(CameraIntrinsics::from_cmin(&c.to_cmin().unwrap()), Ok(c));
    assert_eq!(
        c.pixel_matrix(128, 48).unwrap(),
        [96., -0.25, 64., 0., 72., 24., 0., 0., 1.]
    );
    assert_eq!(c.range((128, 48), (64., 24.), 12.), Ok(12.));
    assert_eq!(c.range((128, 48), (136., 24.), 4.), Ok(5.));
    assert!(c.pixel_matrix(0, 48).is_err());
    let mut bad = c;
    bad.focal_length_y = None;
    assert!(bad.to_cmin().is_err());
    bad.skew = 0.;
    assert_eq!(bad.pixel_matrix(128, 48).unwrap()[4], 96.);
    let mut data = bad.to_cmin().unwrap();
    data[0] = 1;
    assert!(CameraIntrinsics::from_cmin(&data).is_err());
    let cal = DepthCalibration {
        representation: z(DepthType::UniformZ),
        intrinsics: Some(c),
    };
    let mut sample = cal.to_sample().unwrap();
    assert_eq!(DepthCalibration::from_sample(&sample), Ok(cal));
    sample.extend_from_slice(&[0; 8]);
    assert!(DepthCalibration::from_sample(&sample).is_err());
}

#[test]
fn nonlinear_itu_g10_breakpoints_rounding_and_standard_z() {
    let mut r = Rep {
        d_min: Some(1.),
        d_max: Some(256.),
        disparity_reference_view: Some(3),
        nonlinear_model: vec![1, 3, 7],
        ..Rep::new(DepthType::NonuniformDisparity)
    };
    let s = StereoCalibration {
        focal_length: 512.,
        baseline: 0.25,
        disparity_at_infinity: 0.,
    };
    // (x,y) breakpoints (0,0) (62,64) (124,130) (184,198) (255,255).
    for (x, y) in [
        (0, 0),
        (31, 32),
        (62, 64),
        (93, 97),
        (124, 130),
        (154, 164),
        (184, 198),
        (255, 255),
    ] {
        assert_eq!(r.linear_disparity_code(x, 8), Ok(y));
        assert_eq!(r.distance(x, 8, Some(s)), Ok(128. / f64::from(y + 1)));
    }
    for bits in [8, 10, 12, 16] {
        let last = ((1u32 << bits) - 1) as u16;
        let z = z(DepthType::UniformZ);
        assert_eq!(z.distance_h265(0, bits, None), Ok(8.));
        assert_eq!(z.distance_h265(last, bits, None), Ok(0.25));
        assert_eq!(r.linear_disparity_code(last, bits), Ok(last));
    }
    r.nonlinear_model = vec![0; 63];
    for x in 0..=255 {
        assert_eq!(r.linear_disparity_code(x, 8), Ok(x));
    }
    for bad in [vec![], vec![0; 64], vec![1, 3, 67], vec![65536], vec![127]] {
        r.nonlinear_model = bad;
        assert!(r.linear_disparity_code(0, 8).is_err());
    }
}

#[test]
fn cmex_roundtrip_optional_zero_signed_positions_and_world_transform() {
    use heif_core::CameraExtrinsics as Pose;
    for large_orientation in [false, true] {
        let p = Pose {
            position: [Some(-10), Some(0), None],
            quaternion_xyz: Some([0.5, -0.5, 0.5]),
            large_orientation,
            world_coordinate_system_id: Some(0),
        };
        let b = p.to_cmex().unwrap();
        assert_eq!(Pose::from_cmex(&b), Ok(p));
        assert_eq!(
            p.rotation_matrix().unwrap(),
            [0., -1., 0., 0., 0., -1., 1., 0., 0.]
        );
        let w = p.camera_to_world([2., 3., 4.], 0.1).unwrap();
        assert_eq!(w, [-4., -4., 2.]);
        assert_eq!(p.world_to_camera(w, 0.1).unwrap(), [2., 3., 4.]);
        assert!(p.world_to_camera(w, 0.).is_err());
        for i in 0..b.len() {
            assert!(Pose::from_cmex(&b[..i]).is_err());
        }
        let mut b = b;
        b.push(0);
        assert!(Pose::from_cmex(&b).is_err());
    }
    assert_eq!(Pose::from_cmex(&[0; 4]).unwrap(), Pose::default());
    for b in [
        &[0, 0, 0, 64][..],
        &[1, 0, 0, 0],
        &[0, 0, 0, 8, 64, 0, 64, 0, 0, 0],
    ] {
        assert!(Pose::from_cmex(b).is_err());
    }
    for x in [1.1, f64::NAN, f64::INFINITY] {
        assert!(
            Pose {
                quaternion_xyz: Some([x, 0., 0.]),
                ..Default::default()
            }
            .to_cmex()
            .is_err()
        );
    }
}

#[test]
fn camera_projection_keeps_skew_and_inverts_crop_in_association_order() {
    use heif_core::GridTransform::*;
    let c = camera();
    let crop = Crop {
        left: 2,
        top: 3,
        width: 32,
        height: 24,
    };
    let t = c
        .projection((128, 48), &[crop, Rotate(1), Mirror(1)])
        .unwrap();
    assert_eq!(t.display_size(), (24, 32));
    assert_eq!(t.to_display((2., 3.)), (23., 31.));
    assert_eq!(
        t.pixel_matrix(),
        [0., -72., 2., -96., 0.25, -31., 0., 0., 1.]
    );
    assert_eq!(t.unproject((2., -31.), 4.).unwrap(), [0., 0., 4.]);
    for n in 1..=8 {
        let mut ops = heif_core::GridTransform::from_exif_orientation(n)
            .unwrap()
            .to_vec();
        ops.push(crop);
        let t = c.projection((128, 48), &ops).unwrap();
        let v = (13.125, 17.25);
        let a = t.to_original(v);
        assert_eq!(t.to_display(a), v);
        assert!((t.range(v, 5.).unwrap() - c.range((128, 48), a, 5.).unwrap()).abs() < 1e-12);
    }
    for bad in [
        vec![Rotate(4)],
        vec![Mirror(1), Mirror(1)],
        vec![crop, crop],
        vec![CleanAperture([0; 32])],
    ] {
        assert!(c.projection((128, 48), &bad).is_err());
    }
    assert!(t.unproject((f64::NAN, 0.), 4.).is_err());
    assert!(t.unproject((1., 0.), 0.).is_err());
}

// Independent full-table implementation of G-10. Compare every entry,
// including endpoints and halfway values, with the single-code integer path.
#[test]
fn nonlinear_disparity_matches_whole_lut_for_four_depths() {
    for bits in [8, 10, 12, 16] {
        let max = (1u32 << bits) - 1;
        let mut lut = vec![0u16; max as usize + 1];
        let dev = [0, 1, 3, 7, 0];
        let node = |i: usize| {
            let p = max * (i as u32) / 4;
            (p - dev[i], p + dev[i])
        };
        for i in 0..4 {
            let (x1, y1) = node(i);
            let (x2, y2) = node(i + 1);
            for x in x1..=x2 {
                lut[x as usize] = (f64::from(y1)
                    + f64::from((x - x1) * (y2 - y1)) / f64::from(x2 - x1))
                .round() as u16;
            }
        }
        let r = Rep {
            nonlinear_model: vec![1, 3, 7],
            ..Rep::new(DepthType::NonuniformDisparity)
        };
        for (code, value) in lut.into_iter().enumerate() {
            assert_eq!(r.linear_disparity_code(code as u16, bits), Ok(value));
        }
    }
}

#[test]
fn retain_signed_cmin_and_both_fractional_bit_counts() {
    // Same Q formats and edge values as the 1.23.7 C interoperability client.
    for fields in [
        &[0x0c00i32, -2048, -512, 6144][..],
        &[0x1f1001, 0, 32768, -16384, -81920, -1073741824],
        &[0x1f1f01, i32::MAX, i32::MIN, 1073741824, 1, -1],
        &[0x1f0c00, 4096, 2048, 2048],
    ] {
        let bytes: Vec<_> = fields.iter().copied().flat_map(i32::to_be_bytes).collect();
        let (k, shift, skew_shift) = CameraIntrinsics::from_cmin_with_shifts(&bytes).unwrap();
        assert_eq!(k.to_cmin_with_shifts(shift, skew_shift).unwrap(), bytes);
        assert_eq!(
            CameraIntrinsics::from_cmin(&k.to_cmin().unwrap()).unwrap(),
            k
        );
        for n in 0..bytes.len() {
            assert!(CameraIntrinsics::from_cmin(&bytes[..n]).is_err());
        }
        let mut reserved = bytes;
        reserved[3] |= 2;
        assert!(CameraIntrinsics::from_cmin(&reserved).is_err());
    }
    let mut c = camera();
    for bits in [(32, 0), (0, 32), (31, 1)] {
        assert!(c.to_cmin_with_shifts(bits.0, bits.1).is_err());
    }
    c.focal_length_y = Some(0.25);
    assert!(c.to_cmin_with_shifts(0, 1).is_err());
    c.focal_length_x = f64::MIN_POSITIVE;
    assert!(c.to_cmin().is_err());
}

#[test]
fn singular_camera_metadata_roundtrips_but_cannot_back_project() {
    for c in [
        CameraIntrinsics {
            focal_length_x: 0.,
            ..camera()
        },
        CameraIntrinsics {
            focal_length_y: Some(0.),
            ..camera()
        },
    ] {
        assert_eq!(
            CameraIntrinsics::from_cmin(&c.to_cmin().unwrap()).unwrap(),
            c
        );
        assert!(c.range((128, 64), (1., 2.), 3.).is_err());
        let p = c.projection((128, 64), &[]).unwrap();
        assert!(p.unproject((1., 2.), 3.).is_err());
        assert!(p.range((1., 2.), 3.).is_err());
    }
    let signed = CameraIntrinsics {
        focal_length_x: -0.75,
        ..camera()
    };
    assert_eq!(signed.range((128, 64), (-8., 32.), 4.), Ok(5.));
}

#[test]
fn libheif_intrinsics_after_fractional_aperture_rotation_and_mirror() {
    use heif_core::{GridTransform::*, ImageIndex, SingleImage, mux_calibrated_image};
    let image = SingleImage::Avif {
        config: [0x81, 0, 12, 0],
        packet: b"camera",
    }
    .mux(128, 64)
    .unwrap();
    assert_eq!(
        ImageIndex::parse(&image)
            .unwrap()
            .libheif_camera_intrinsics(1),
        Ok(None)
    );
    let camera = CameraIntrinsics {
        focal_length_x: 0.,
        focal_length_y: Some(-1.25),
        principal_point_x: 0.5,
        principal_point_y: -0.25,
        skew: -0.5,
    };
    let mut aperture = [0; 32];
    for (part, v) in aperture
        .chunks_exact_mut(4)
        .zip([117u32, 2, 87, 2, 33333, 99999, 3, 4])
    {
        part.copy_from_slice(&v.to_be_bytes());
    }
    // Values exposed by libheif 1.23.7, including Fraction's reduction
    // of 33333/99999 to 16666/49999 and the rounded 59×44 display size.
    for (mirror, expected) in [
        (1, [0., -80., -20.4166733334667, -17., 0.5]),
        (0, [0., 80., 63.4166733334667, 75., -0.5]),
    ] {
        let ops = [CleanAperture(aperture), Rotate(1), Mirror(mirror)];
        let out = mux_calibrated_image(&image, &camera, None, &ops).unwrap();
        let index = ImageIndex::parse(&out).unwrap();
        let id = index.primary_id();
        assert_eq!(index.camera_intrinsics(id), Ok(Some(camera)));
        let observed = index.libheif_camera_intrinsics(id).unwrap().unwrap();
        for (x, y) in observed.into_iter().zip(expected) {
            assert!((x - y).abs() <= 1e-12, "{observed:?} versus {expected:?}");
        }
    }
}
