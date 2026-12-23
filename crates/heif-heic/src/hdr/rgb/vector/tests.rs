// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;
use crate::hdr::{Display, IsoGainMapMetadata, RgbGainMap};

#[test]
fn rgb_matrix_matches_scalar_for_every_scale_phase_and_direction() {
    #[cfg(target_arch = "x86_64")]
    if !is_x86_feature_detected!("avx2") {
        return;
    }
    #[cfg(target_arch = "aarch64")]
    if !std::arch::is_aarch64_feature_detected!("neon") {
        return;
    }
    // Unequal parameters make swapping channels or sharing a curve visible.
    let m = IsoGainMapMetadata {
        channels: 3,
        use_base_colour_space: true,
        base_hdr_headroom: 0.,
        alternate_hdr_headroom: 1.,
        gain_map_min: [-0.51, 0., -1.5],
        gain_map_max: [2.25, 1.9, 3.1],
        gamma: [1., 0.9, 1.17],
        base_offset: [0.00001, 0.01, 0.001],
        alternate_offset: [0.001, 0.012, 0.003],
    };
    let mat = [
        [1.66, -0.588, -0.072],
        [-0.125, 1.133, -0.008],
        [-0.018, -0.101, 1.119],
    ];
    let matrix = Matrix(mat, mat.map(|r| r.map(f64::from)));
    let display = Display {
        stops: 1.,
        matrix: Some(matrix),
    };
    let width = 73;
    let values: Vec<_> = (0..width * 6)
        .map(|i| {
            if i % 19 < 4 {
                255
            } else {
                (i * 197 + i / 5) as u8
            }
        })
        .collect();
    let mut map = RgbGainMap {
        width: width as u32,
        height: 2,
        headroom: 2.,
        rgb: values.clone(),
    };
    for s in [1, 2, 4] {
        let w = width * s;
        let comp = Colour::new(&mut map, &m, (w, 2 * s), display).unwrap();
        let src: Vec<_> = (0..3 * w + 1).map(|i| (i * 139 + i / 13) as u8).collect();
        for dy in 0..2 * s {
            let (a, b) = values.split_at(3 * width);
            let rows = (a, b, dy);
            for x in 0..8 {
                for n in [8, 9, 17, 18, 31, 44, w - x - 1, w - x] {
                    for flip in [false, true] {
                        let input = &src[1..1 + 3 * n];
                        let mut reference = vec![0x5a; 6 * n + 2];
                        let mut out = reference.clone();
                        comp.scalar(x, input, &mut reference[1..1 + 6 * n], flip, rows);
                        let taken =
                            comp.vector_row(&matrix, x, input, &mut out[1..1 + 6 * n], flip, rows);
                        if n >= 17 {
                            assert!(taken);
                        }
                        if taken {
                            assert_eq!(out, reference, "s={s}, x={x}, n={n}, dy={dy}, flip={flip}");
                        }
                    }
                }
            }
        }
    }
}
