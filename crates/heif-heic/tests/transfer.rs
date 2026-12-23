// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_heic::{DecodeError, HdrImage, HdrPrimaries, HdrTransfer, WideFormat};

fn direct([r, g, b]: [u16; 3], h: f64, transfer: HdrTransfer) -> [u16; 3] {
    let d = [r, g, b].map(|c| f64::from(c) / 65535. * h * 203.);
    let v = match transfer {
        HdrTransfer::Pq => d.map(|x| {
            let p = (x.min(10000.) / 10000.).powf(2610. / 16384.);
            ((0.8359375 + 18.8515625 * p) / (1. + 18.6875 * p)).powf(2523. / 32.)
        }),
        HdrTransfer::Hlg => {
            let y = (0.2627 * d[0] + 0.678 * d[1] + 0.0593 * d[2]) / 1000.;
            let gain = if y > 0. { y.powf(-1. / 6.) } else { 0. };
            d.map(|x| {
                let scene = x * gain / 1000.;
                if scene <= 1. / 12. {
                    (3. * scene).sqrt()
                } else {
                    0.17883277 * (12. * scene - 0.28466892).ln() + 0.55991073
                }
            })
        }
    };
    v.map(|x| (x.min(1.) * 1023.).round() as u16)
}

fn img(h: f32, values: &[[u16; 3]]) -> HdrImage {
    HdrImage {
        width: values.len() as u32,
        height: 1,
        headroom: h,
        rgb16_le: values
            .iter()
            .flatten()
            .flat_map(|x| x.to_le_bytes())
            .collect(),
    }
}

#[test]
fn full_rgb16_ramp_and_saturated_colours_match_independent_bt2100() {
    let mut samples: Vec<_> = (0..=65535u16)
        .map(|i| [i, i.rotate_left(7), i.wrapping_mul(257)])
        .collect();
    samples.extend([
        [0; 3],
        [65535; 3],
        [1, 0, 0],
        [0, 1, 0],
        [0, 0, 1],
        [65535, 0, 0],
        [0, 65535, 0],
        [0, 0, 65535],
        [32768; 3],
    ]);
    for h in [1., 2., 3.25, 4., 128.] {
        for transfer in [HdrTransfer::Pq, HdrTransfer::Hlg] {
            let input = img(h, &samples);
            let ptr = input.rgb16_le.as_ptr();
            let result = input
                .into_bt2020_10bit_with_threads(HdrPrimaries::Bt2020, transfer, 3)
                .unwrap();
            assert_eq!(result.bytes.as_ptr(), ptr);
            assert_eq!(result.bit_depth, 10);
            assert_eq!(result.format, WideFormat::RgbLe);
            assert!(result.source_color.full_range);
            assert_eq!(
                (result.source_color.primaries, result.source_color.matrix),
                (9, 0)
            );
            assert_eq!(
                result.source_color.transfer,
                if transfer == HdrTransfer::Pq { 16 } else { 18 }
            );
            for (&sample, rgb) in samples.iter().zip(result.bytes.chunks_exact(6)) {
                let got = [0, 2, 4].map(|i| u16::from_le_bytes([rgb[i], rgb[i + 1]]));
                assert_eq!(
                    got,
                    direct(sample, f64::from(h), transfer),
                    "{sample:?} h={h} {transfer:?}"
                );
            }
        }
    }
}

#[test]
fn output_rejects_bad_dimensions_lengths_headroom_and_thread_counts() {
    let render = |image: HdrImage, threads| {
        image.into_bt2020_10bit_with_threads(HdrPrimaries::Srgb, HdrTransfer::Hlg, threads)
    };
    for h in [0.999, -1., f32::NAN, f32::INFINITY] {
        assert!(render(img(h, &[[0; 3]]), 1).is_err());
    }
    for n in [0, 65] {
        assert!(render(img(1., &[[0; 3]]), n).is_err());
    }
    let mut input = img(1., &[[0; 3]]);
    input.rgb16_le.pop();
    assert!(render(input, 1).is_err());
    let mut huge = img(1., &[]);
    huge.width = u32::MAX;
    huge.height = 2;
    assert_eq!(render(huge, 1).unwrap_err(), DecodeError::Limit);
}

#[test]
fn p3_and_srgb_transform_precedes_signal_encoding() {
    let input = img(2., &[[65535, 0, 0], [65535; 3], [0; 3]]);
    for (source, red) in [
        (HdrPrimaries::DisplayP3, [0.7538330344, 0.045743849, 0.]),
        (
            HdrPrimaries::Srgb,
            [0.6274038959, 0.0690972894, 0.0163914389],
        ),
    ] {
        for transfer in [HdrTransfer::Pq, HdrTransfer::Hlg] {
            let result = input.to_bt2020_10bit(source, transfer).unwrap();
            let approx = red.map(|v: f64| (v * 65535.).round() as u16);
            for (got, expected) in result.bytes.chunks_exact(2).zip(
                [approx, [65535; 3], [0; 3]]
                    .into_iter()
                    .flat_map(|v| direct(v, 2., transfer)),
            ) {
                assert!(expected.abs_diff(u16::from_le_bytes([got[0], got[1]])) <= 1);
            }
        }
    }
}
