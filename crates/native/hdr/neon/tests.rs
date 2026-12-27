// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;
use crate::hdr::{Display, GainMap, IsoGainMapMetadata};

fn map(w: u32, h: u32) -> GainMap {
    GainMap {
        width: w,
        height: h,
        headroom: Some(2.),
        samples: (0..w * h).map(|p| (p * 97 + p / 3) as u8).collect(),
    }
}

fn compositor(map: &GainMap, size: (usize, usize), m: [[f32; 3]; 3]) -> Compositor<'_> {
    let metadata = IsoGainMapMetadata {
        channels: 1,
        use_base_colour_space: true,
        base_hdr_headroom: 0.,
        alternate_hdr_headroom: 1.,
        gain_map_min: [-0.5; 3],
        gain_map_max: [2.25; 3],
        gamma: [1.; 3],
        base_offset: [0.00001; 3],
        alternate_offset: [0.001; 3],
    };
    let matrix = Matrix(m, m.map(|row| row.map(f64::from)));
    Compositor::iso_display(
        map,
        &metadata,
        size,
        true,
        Display {
            stops: 1.,
            matrix: Some(matrix),
        },
    )
    .unwrap()
}

const P3_TO_2020: [[f32; 3]; 3] = [
    [0.75383306, 0.19859737, 0.047569595],
    [0.04574385, 0.9417772, 0.012478931],
    [-0.0012103404, 0.017601717, 0.9836086],
];

#[test]
fn matrix_strips_match_scalar_with_clipping_flips_and_unaligned_edges() {
    if !is_aarch64_feature_detected!("neon") {
        return;
    }
    let narrow = [
        [1.66, -0.588, -0.072],
        [-0.125, 1.133, -0.008],
        [-0.018, -0.101, 1.119],
    ];
    for (map, size) in [
        (map(278, 11), (556, 22)),
        (map(195, 9), (555, 26)),
        (map(4, 1), (8, 2)),
    ] {
        let (w, h) = size;
        let input: Vec<_> = (0..w * 3 + 1).map(|p| (p * 149 + p / 5) as u8).collect();
        for matrix in [P3_TO_2020, narrow] {
            let c = compositor(&map, size, matrix);
            for n in [8, 9, 15, 16, 17, 31, 62, 127, 255, 256, 257, 511, 514, w] {
                if n > w {
                    continue;
                }
                for x in [0, 1, 2, 7, w - n] {
                    if x + n > w {
                        continue;
                    }
                    for y in [0, 1, h / 2, h - 2, h - 1] {
                        for flip in [false, true] {
                            let src = &input[1..1 + 3 * n];
                            let mut expected = vec![0x55; 6 * n + 2];
                            let mut actual = expected.clone();
                            c.compose_row::<false>(x, y, src, &mut expected[1..1 + 6 * n], flip);
                            assert!(c.matrix_row(
                                c.matrix.as_ref().unwrap(),
                                x,
                                y,
                                src,
                                &mut actual[1..1 + 6 * n],
                                flip
                            ));
                            assert_eq!(actual, expected, "{x},{y} len {n} flip {flip}");
                        }
                    }
                }
            }
        }
    }
}

// Check the factors *before* the matrix. Equal RGB16 alone could hide
// one-ULP errors in gain interpolation, particularly near saturation.
#[test]
fn fractional_factors_keep_pixel_centres_and_lut_endpoints() {
    if !is_aarch64_feature_detected!("neon") {
        return;
    }
    for (w, h, width, height) in [
        (8, 7, 17, 15),
        (9, 6, 35, 23),
        (19, 13, 54, 37),
        (47, 27, 95, 54),
        (1406, 968, 4000, 2754),
    ] {
        let mut map = map(w, h);
        for (i, pixel) in map.samples.iter_mut().enumerate() {
            if i / 37 % 5 < 2 {
                *pixel = if i / 37 % 5 == 0 { 0 } else { 255 };
            }
        }
        let comp = compositor(&map, (width, height), P3_TO_2020);
        let mut reference = vec![0.; width];
        for y in [0, 1, 2, height / 2, height - 2, height - 1] {
            comp.fractional_factors(0, y, &mut reference);
            for x in [0, 1, 2, 3, width / 2, width - 12, width - 4] {
                let mut out = vec![0.; (width - x) & !3];
                // SAFETY: feature checked and the strip fits the image.
                assert!(unsafe { fractional::fill(&comp, x, y, &mut out) });
                assert_eq!(out, reference[x..x + out.len()], "{x} {y} {width}");
            }
        }
    }
}

#[test]
fn rgb16_rounds_then_saturates_and_stores_exactly_four_pixels() {
    if !is_aarch64_feature_detected!("neon") {
        return;
    }
    let id = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
    let matrix = Matrix(id, id.map(|row| row.map(f64::from)));
    let pixels = [
        [-400., 0.49999994, 0.5, 1.5],
        [255.5, 65534.25, 65534.5, 65535.],
        [70000., 4.3e9, 32768., 0.],
    ];
    let mut dst = [0x33; 29];
    let mut expected = dst;
    for i in 0..4 {
        matrix.write(&mut expected[1 + i * 6..][..6], pixels.map(|v| v[i]));
    }
    // SAFETY: feature checked and every channel has four elements.
    unsafe {
        write_rgb(
            &matrix,
            pixels.map(|v| vld1q_f32(v.as_ptr())),
            &mut dst[1..],
        );
    }
    assert_eq!(dst, expected);
}

// Exercise production-size strips in release mode on the native runner.
// Compare the RGB16 bytes before reporting stage timings.
#[cfg(feature = "bench")]
#[test]
#[ignore = "run explicitly in release mode with --features bench"]
fn matrix_stages() {
    use std::{hint::black_box, time::Instant};
    assert!(is_aarch64_feature_detected!("neon"));
    const N: usize = 512;
    let input: [u8; N * 3] = std::array::from_fn(|p| (p * 149 + p / 5) as u8);
    for (kind, gain) in [("half", map(2000, 1377)), ("frac", map(1406, 968))] {
        let c = compositor(&gain, (4000, 2754), P3_TO_2020);
        let matrix = c.matrix.as_ref().unwrap();
        let mut dst = [0; N * 6];
        let mut expected = [0; N * 6];
        for y in [0, 1376, 2753] {
            for flip in [false, true] {
                c.compose_row::<false>(512, y, &input, &mut expected, flip);
                assert!(c.matrix_row(matrix, 512, y, &input, &mut dst, flip));
                assert_eq!(dst, expected);
            }
        }
        for stage in ["scalar", "neon"] {
            let start = Instant::now();
            for _ in 0..2048 {
                let (src, out) = (black_box(&input), black_box(&mut dst));
                if stage == "scalar" {
                    c.compose_row::<false>(512, 1376, src, out, false);
                } else {
                    assert!(c.matrix_row(matrix, 512, 1376, src, out, false));
                }
            }
            println!(
                "stage,{kind}_row_{stage},0,{}",
                start.elapsed().as_nanos() / 2048
            );
        }
    }
}
