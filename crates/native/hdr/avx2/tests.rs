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
    if !is_x86_feature_detected!("avx2") {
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

// A cache-resident diagnostic, separate from the real-image A/D benchmark.
// Time complete rows as well as the matrix and output stages in isolation.
#[cfg(feature = "bench")]
#[test]
#[ignore = "run explicitly in release mode with --features bench"]
fn matrix_stages() {
    use std::{hint::black_box, time::Instant};
    if !is_x86_feature_detected!("avx2") {
        return;
    }
    const N: usize = 512;
    const LOOPS: usize = 2048;
    fn measure(label: &str, mut f: impl FnMut()) {
        for _ in 0..64 {
            f();
        }
        for round in 0..7 {
            let start = Instant::now();
            for _ in 0..LOOPS {
                f();
            }
            println!(
                "stage,{label},{round},{},{}",
                LOOPS * N,
                start.elapsed().as_nanos()
            );
        }
    }
    let input: Vec<u8> = (0..3 * N).map(|i| (i * 139 + i / 17) as u8).collect();
    let mut dst = [0u8; N * 6];
    let mut factors = [0.; N];
    let half = map(2000, 1377);
    let frac = map(1406, 968);
    let c = compositor(&half, (4000, 2754), P3_TO_2020);
    let d = compositor(&frac, (4000, 2754), P3_TO_2020);
    let matrix = c.matrix.as_ref().unwrap();
    for (kind, comp) in [("half", &c), ("frac", &d)] {
        measure(&format!("{kind}_row_scalar"), || {
            comp.compose_row::<false>(512, 1376, black_box(&input), black_box(&mut dst), false);
        });
        measure(&format!("{kind}_row_avx2"), || {
            assert!(comp.matrix_row(
                matrix,
                512,
                1376,
                black_box(&input),
                black_box(&mut dst),
                false
            ));
        });
    }
    measure("frac_factors", || {
        d.fractional_factors(512, 1376, black_box(&mut factors));
    });
    measure("half_factors", || {
        // SAFETY: feature checked above, N samples within the half-size map.
        unsafe {
            c.half_factors(512, 1376, black_box(&mut factors));
        }
    });
    let codes: Vec<[f32; 3]> = input
        .chunks_exact(3)
        .zip(factors)
        .map(|(rgb, f)| std::array::from_fn(|ch| c.rgb[rgb[ch] as usize] * f + (c.bias - 0.5)))
        .collect();
    measure("quantize_store", || {
        for (out, rgb) in black_box(&mut dst)
            .chunks_exact_mut(6)
            .zip(black_box(&codes))
        {
            for (word, &v) in out.chunks_exact_mut(2).zip(rgb) {
                word.copy_from_slice(&((v + 0.5) as u16).to_le_bytes());
            }
        }
    });
    measure("matrix_quantize_store", || {
        for (out, &rgb) in black_box(&mut dst)
            .chunks_exact_mut(6)
            .zip(black_box(&codes))
        {
            matrix.write(out, rgb);
        }
    });
    let reference = dst;
    measure("linear_matrix_store_scalar", || {
        for ((out, rgb), &f) in black_box(&mut dst)
            .chunks_exact_mut(6)
            .zip(black_box(&input).chunks_exact(3))
            .zip(black_box(&factors))
        {
            c.write_pixel::<false>(out, rgb, f);
        }
    });
    assert_eq!(reference, dst);
    measure("linear_matrix_store_avx2", || {
        // SAFETY: AVX2 checked, N is a multiple of eight, all slices hold N pixels.
        unsafe {
            c.transform(
                matrix,
                black_box(&factors),
                black_box(&input),
                black_box(&mut dst),
                false,
            );
        }
    });
    assert_eq!(reference, dst);
}
