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
