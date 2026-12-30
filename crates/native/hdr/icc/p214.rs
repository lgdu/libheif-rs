// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{IccIntent::*, IccLut, IccTarget, word};
use crate::{
    HdrImage, HdrPrimaries, SdrToneMap,
    icc_fixture::{linear_profile, v4},
};

fn image(codes: &[u16], headroom: f32) -> HdrImage {
    HdrImage {
        width: (codes.len() / 3) as u32,
        height: 1,
        headroom,
        rgb16_le: codes.iter().flat_map(|v| v.to_le_bytes()).collect(),
    }
}

#[test]
fn rendering_intent_and_both_lut_directions() {
    let codes: Vec<u16> = [0, 1, 8192, 21845, 32768, 49151, 65534, 65535]
        .into_iter()
        .flat_map(|r| {
            [0, 16384, 32768, 65535].into_iter().flat_map(move |g| {
                [0, 21845, 43690, 65535]
                    .into_iter()
                    .flat_map(move |b| [r, g, b])
            })
        })
        .collect();
    let frame = image(&codes, 1.);
    // A fresh directory per run, populated for the external Little CMS
    // test only. Each codec runs the same shared native renderer.
    let dir = std::env::var_os("HEIF_P214_ICC_OUTPUT").map(std::path::PathBuf::from);
    let write = |name: &str, bytes: &[u8]| {
        if !cfg!(heif_av1) {
            if let Some(dir) = &dir {
                std::fs::write(dir.join(name), bytes).unwrap();
            }
        }
    };
    write("samples.bin", &frame.rgb16_le);
    for (label, lab, wide) in [
        ("xyz8", false, false),
        ("xyz16", false, true),
        ("lab8", true, false),
        ("lab16", true, true),
    ] {
        let profile = v4(lab, wide);
        write(&format!("{label}.icc"), &profile);
        let mut inputs = Vec::new();
        let mut outputs = Vec::new();
        for (i, intent) in [Perceptual, RelativeColorimetric, Saturation]
            .into_iter()
            .enumerate()
        {
            let input = IccLut::from_profile_with_intent(&profile, intent).unwrap();
            let target = IccTarget::from_profile(&profile, intent).unwrap();
            let a: Vec<_> = codes
                .chunks_exact(3)
                .flat_map(|v| input.linear_bt2020(v.try_into().unwrap()))
                .collect();
            let b = frame
                .to_icc16(HdrPrimaries::Bt2020, &target, SdrToneMap::Clip, 1.)
                .unwrap();
            assert!(a.iter().all(|v| v.is_finite()));
            assert!(!inputs.contains(&a));
            assert!(!outputs.contains(&b));
            write(
                &format!("{label}-{i}-in.bin"),
                &a.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>(),
            );
            write(
                &format!("{label}-{i}-out.bin"),
                &b.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>(),
            );
            inputs.push(a);
            outputs.push(b);
        }
    }
}

#[test]
fn truncated_overlapping_or_missing_stages_and_intents() {
    let valid = v4(false, true);
    let at = word(&valid[136..]);
    let clut = at + word(&valid[at + 24..]);
    for (index, value) in [
        (8, 2),
        (at + 8, 4),
        (at + 9, 1),
        (at + 15, 0),
        (at + 15, 33),
        (at + 19, 32),
        (at + 19, 36),
        (at + 23, 0),
        (at + 27, 0),
        (at + 31, 0),
        (at + 32 + 14, 1),
        (clut, 1),
        (clut + 3, 1),
        (clut + 16, 3),
        (clut + 17, 1),
    ] {
        let mut test = valid.clone();
        test[index] = value;
        assert!(IccLut::from_profile(&test).is_err(), "offset {index}");
    }
    for i in [0, 3] {
        let p = 140 + 12 * i;
        for n in 0..word(&valid[p..]) {
            let mut test = valid.clone();
            test[p..p + 4].copy_from_slice(&(n as u32).to_be_bytes());
            let error = if i == 0 {
                IccLut::from_profile(&test).is_err()
            } else {
                IccTarget::from_profile(&test, Perceptual).is_err()
            };
            assert!(error, "tag {i} length {n}");
        }
    }
    let mut test = valid;
    for i in [1, 4] {
        test[132 + i * 12] = b'X';
    }
    assert!(IccLut::from_profile(&test).is_ok());
    assert!(IccLut::from_profile_with_intent(&test, RelativeColorimetric).is_err());
    assert!(IccTarget::from_profile(&test, RelativeColorimetric).is_err());
}

#[test]
fn target_peak_and_tone_mapping_boundaries() {
    let profile = linear_profile();
    let target = IccTarget::from_profile(&profile, RelativeColorimetric).unwrap();
    let ramp = [0u16, 4096, 16384, 32768, 65535];
    let frame = image(
        &ramp.into_iter().flat_map(|v| [v; 3]).collect::<Vec<_>>(),
        4.,
    );
    for source in [
        HdrPrimaries::Srgb,
        HdrPrimaries::DisplayP3,
        HdrPrimaries::Bt2020,
    ] {
        for peak in [1., 2., 4., 8.] {
            for mapping in [SdrToneMap::Clip, SdrToneMap::Reinhard] {
                let words = frame.to_icc16(source, &target, mapping, peak).unwrap();
                for (&sample, actual) in ramp.iter().zip(words.chunks_exact(3)) {
                    let white = 4. / f64::from(peak);
                    let y = f64::from(sample) / 65535. * white;
                    let expected = if white > 1. && mapping == SdrToneMap::Reinhard {
                        y * (1. + y / white.powi(2)) / (1. + y)
                    } else {
                        y
                    };
                    for &v in actual {
                        assert!(v.abs_diff((65535. * expected).round() as u16) <= 3);
                    }
                }
            }
        }
    }
    for invalid in [0., 0.5, f32::NAN, f32::INFINITY] {
        assert!(
            frame
                .to_icc16(HdrPrimaries::Srgb, &target, SdrToneMap::Clip, invalid)
                .is_err()
        );
    }
    let mut bad = profile;
    bad.copy_within(224..236, 244);
    assert!(IccTarget::from_profile(&bad, Perceptual).is_err());
}
