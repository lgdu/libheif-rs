// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{Curve, IccIntent::*, IccLut, IccSource, IccTarget};
use crate::{HdrImage, HdrPrimaries, SdrToneMap, icc_fixture::linear_profile};

fn linear(rgb: [u16; 3]) -> HdrImage {
    HdrImage {
        width: 1,
        height: 1,
        headroom: 1.,
        rgb16_le: rgb.into_iter().flat_map(u16::to_le_bytes).collect(),
    }
}

#[test]
fn p218_absolute_display_white_is_bidirectional_and_versioned() {
    let mut data = linear_profile();
    data[8] = 4;
    // A synthetic half-luminance media white isolates the PCS scaling.
    for word in data[284..296].chunks_exact_mut(4) {
        let v = u32::from_be_bytes(word[..].try_into().unwrap());
        word.copy_from_slice(&(v / 2).to_be_bytes());
    }
    let code = [12800, 26000, 14000];
    let read = |data: &[u8], intent| {
        IccSource::from_profile(data, intent)
            .unwrap()
            .linear_bt2020(code)
    };
    let a = read(&data, AbsoluteColorimetric);
    let r = read(&data, RelativeColorimetric);
    for (x, y) in a.into_iter().zip(r) {
        assert!((x * 2. - y).abs() < 0.00003);
    }
    let hdr = linear(a.map(|v| (v * 65535.).round() as u16));
    let t = IccTarget::from_profile(&data, AbsoluteColorimetric).unwrap();
    let out = hdr
        .to_icc16(HdrPrimaries::Bt2020, &t, SdrToneMap::Clip, 1.)
        .unwrap();
    for (x, y) in out.iter().zip(code) {
        assert!(x.abs_diff(y) <= 3);
    }
    data[8] = 2;
    assert_eq!(
        read(&data, AbsoluteColorimetric),
        read(&data, RelativeColorimetric)
    );
    data[8] = 4;
    data[288..292].fill(0);
    assert!(IccSource::from_profile(&data, AbsoluteColorimetric).is_err());
    assert!(IccTarget::from_profile(&data, AbsoluteColorimetric).is_err());
    assert!(IccTarget::from_profile(&data, RelativeColorimetric).is_ok());
}

#[test]
fn p218_device_curves_accept_only_zero_alignment() {
    let mut gamma = *b"curv\0\0\0\0\0\0\0\x01\x02\0\0\0";
    assert!((Curve::parse(&gamma).unwrap().linear(0.5) - 0.25).abs() < 1e-12);
    assert!(Curve::parse(&gamma[..15]).is_none());
    assert!(Curve::parse(&gamma[..14]).is_some());
    assert!(Curve::parse(&gamma[..13]).is_none());
    gamma[15] = 1;
    assert!(Curve::parse(&gamma).is_none());
    let sampled = b"curv\0\0\0\0\0\0\0\x03\0\0\x40\0\xff\xff\0\0";
    assert_eq!(Curve::parse(sampled).unwrap().linear(1.), 1.);
}

#[test]
fn p218_classic_output_matrix_precedes_shapers() {
    for wide in [false, true] {
        let mut data = IccLut::identity_profile(wide);
        data[132..136].copy_from_slice(b"B2A1");
        let image = linear([65535; 3]);
        let display = |profile: &[u8]| {
            let t = IccTarget::from_profile(profile, RelativeColorimetric).unwrap();
            image
                .to_icc16(HdrPrimaries::Bt2020, &t, SdrToneMap::Clip, 1.)
                .unwrap()
        };
        let plain = display(&data);
        let offset = 144 + 12;
        // Replace the first matrix row with [1, -1/4, 0]. White in XYZ
        // has Y = 1, encoded as 32768 at the input of the device table.
        data[offset + 4..offset + 8].copy_from_slice(&(-16384_i32).to_be_bytes());
        let shifted = display(&data);
        assert!(plain[0].abs_diff(shifted[0]).abs_diff(8192) <= 1);
        assert_eq!(plain[1..], shifted[1..]);
        assert!(IccTarget::from_profile(&data, Saturation).is_err());
        assert!(IccSource::from_profile(&data, RelativeColorimetric).is_err());
        data[offset..offset + 12].fill(0);
        assert!(IccTarget::from_profile(&data, RelativeColorimetric).is_err());
    }
}

#[test]
fn p218_nonzero_black_is_not_a_colorimetric_offset() {
    let mut p = linear_profile().to_vec();
    p[8] = 2;
    p[304..308].copy_from_slice(&2u32.to_be_bytes());
    p.extend([0x08, 0x00, 0xff, 0xff]);
    let n = p.len() as u32;
    p[..4].copy_from_slice(&n.to_be_bytes());
    for i in 4..7 {
        p[132 + i * 12 + 11] = 16;
    }
    for intent in [
        RelativeColorimetric,
        AbsoluteColorimetric,
        Perceptual,
        Saturation,
    ] {
        let device = IccSource::from_profile(&p, intent).unwrap();
        let black = device.linear_bt2020([0; 3]);
        for v in black {
            let expected = if matches!(intent, Perceptual | Saturation) {
                0.
            } else {
                2048. / 65535.
            };
            assert!((v - expected).abs() < 0.00001, "{intent:?} {v}");
        }
    }
}

#[test]
fn p218_reject_ambiguous_transforms_without_silently_changing_pcs() {
    let mut p = linear_profile();
    p[20..24].copy_from_slice(b"Lab ");
    assert!(IccSource::from_profile(&p, RelativeColorimetric).is_err());
    assert!(IccTarget::from_profile(&p, RelativeColorimetric).is_err());
    for (output, signature) in [(true, b"B2D0"), (false, b"D2B0")] {
        // Insert an unsupported multi-process tag next to a usable A2B0
        // or B2A0. The tag shares a range, as permitted by ICC.
        let mut p = IccLut::identity_profile(true);
        p[132..136].copy_from_slice(if output { b"B2A0" } else { b"A2B0" });
        p[128..132].copy_from_slice(&2u32.to_be_bytes());
        p[136..140].copy_from_slice(&156u32.to_be_bytes());
        let mut tag = p[132..144].to_vec();
        tag[..4].copy_from_slice(signature);
        p.splice(144..144, tag);
        let len = p.len() as u32;
        p[..4].copy_from_slice(&len.to_be_bytes());
        let accepted = |data: &[u8]| {
            if output {
                IccTarget::from_profile(data, Perceptual).is_ok()
            } else {
                IccSource::from_profile(data, Perceptual).is_ok()
            }
        };
        assert!(!accepted(&p));
        p[144..148].copy_from_slice(if output { b"D2B0" } else { b"B2D0" });
        assert!(accepted(&p));
    }
}

#[test]
fn p233_only_the_fixed_point_d50_code_has_exact_unit_scale() {
    let mut data = linear_profile();
    data[8] = 4;
    let sample = |d: &[u8], intent| {
        IccSource::from_profile(d, intent)
            .unwrap()
            .linear_bt2020([65535; 3])
    };
    assert_eq!(
        sample(&data, AbsoluteColorimetric),
        sample(&data, RelativeColorimetric)
    );
    let render = |d: &[u8], intent| {
        let target = IccTarget::from_profile(d, intent).unwrap();
        linear([32768, 49152, 65535])
            .to_icc16(HdrPrimaries::Bt2020, &target, SdrToneMap::Clip, 1.)
            .unwrap()
    };
    assert_eq!(
        render(&data, AbsoluteColorimetric),
        render(&data, RelativeColorimetric)
    );
    data[295] ^= 1;
    assert_ne!(
        sample(&data, AbsoluteColorimetric),
        sample(&data, RelativeColorimetric)
    );
}
