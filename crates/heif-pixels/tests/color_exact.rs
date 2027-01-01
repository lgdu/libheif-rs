// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_pixels::{
    ChromaDownsampling::{Average, Nearest, SharpYuv},
    ColorConversionError,
    ColorLayout::*,
    ColorState, PixelError,
};

const RGB: ColorState = ColorState {
    layout: RgbLe,
    bit_depth: 8,
    alpha: false,
    matrix: 0,
    full_range: true,
};
const YUV: ColorState = ColorState {
    layout: Ycbcr444,
    matrix: 1,
    ..RGB
};

#[test]
fn halves_and_partial_blocks() {
    let primaries = [255, 0, 0, 0, 255, 0, 0, 0, 255];
    let out = RGB
        .rgb_to_ycbcr_exact(3, 1, &primaries, YUV, Average)
        .unwrap();
    assert_eq!(out, [54, 182, 18, 99, 30, 255, 255, 12, 116]);
    for layout in [Ycbcr422, Ycbcr420] {
        let dst = ColorState { layout, ..YUV };
        // Red and green together give Cb=64.25, not the average of
        // already rounded codes 99 and 30. The last blue pixel stands alone.
        let avg = RGB
            .rgb_to_ycbcr_exact(3, 1, &primaries, dst, Average)
            .unwrap();
        assert_eq!(avg, [54, 182, 18, 64, 255, 134, 116]);
        let near = RGB
            .rgb_to_ycbcr_exact(3, 1, &primaries, dst, Nearest)
            .unwrap();
        assert_eq!(near, [54, 182, 18, 99, 255, 255, 116]);
        assert!(matches!(
            RGB.rgb_to_ycbcr_exact(3, 1, &primaries, dst, SharpYuv),
            Err(ColorConversionError::Downsampling)
        ));
    }
    // Exactly 15.5, independent of compiler contraction.
    assert_eq!(
        RGB.rgb_to_ycbcr_exact(1, 1, &[0, 14, 76], YUV, Average)
            .unwrap()[0],
        16
    );
}

#[test]
fn all_matrices_and_depths_agree_with_an_independent_normalized_model() {
    let samples = [
        [0, 0, 0, 0],
        [100, 100, 100, 100],
        [100, 0, 0, 25],
        [0, 100, 0, 50],
        [0, 0, 100, 75],
        [65, 0, 33, 97],
        [17, 33, 100, 49],
        [10, 96, 35, 10],
        [43, 12, 65, 1],
    ];
    for input_depth in [8, 10, 12] {
        let peak = (1 << input_depth) - 1;
        let codes = samples.map(|p| p.map(|c| (c * peak + 50) / 100));
        let norm = codes.map(|p| p.map(|v| f64::from(v) / f64::from(peak)));
        for layout in [RgbLe, RgbBe, PlanarRgb] {
            if layout == RgbBe && input_depth == 8 {
                continue;
            }
            let src = ColorState {
                layout,
                bit_depth: input_depth,
                alpha: true,
                ..RGB
            };
            let mut bytes = Vec::new();
            for i in 0..36 {
                let word = if layout == PlanarRgb {
                    codes[i % 9][i / 9]
                } else {
                    codes[i / 4][i % 4]
                } as u16;
                if layout == RgbBe {
                    bytes.extend(word.to_be_bytes());
                } else if input_depth == 8 {
                    bytes.push(word as u8);
                } else {
                    bytes.extend(word.to_le_bytes());
                }
            }
            for (matrix, kr, kb) in [
                (1, 0.2126, 0.0722),
                (2, 0.299, 0.114),
                (4, 0.3, 0.11),
                (5, 0.299, 0.114),
                (6, 0.299, 0.114),
                (7, 0.212, 0.087),
                (9, 0.2627, 0.0593),
            ] {
                for full_range in [false, true] {
                    for bit_depth in [8, 10, 12] {
                        let dst = ColorState {
                            layout: Ycbcr420,
                            bit_depth,
                            matrix,
                            full_range,
                            alpha: true,
                        };
                        let out = src.rgb_to_ycbcr_exact(3, 3, &bytes, dst, Average).unwrap();
                        let scale = f64::from(1 << (bit_depth - 8));
                        let max = 256.0 * scale - 1.0;
                        let quant = |v: f64| (v + 0.5 + 1e-9).floor().clamp(0.0, max) as u16;
                        let raw = norm.map(|[r, g, b, a]| {
                            let y = kr * r + (1.0 - kr - kb) * g + kb * b;
                            [y, (b - y) / (2.0 - 2.0 * kb), (r - y) / (2.0 - 2.0 * kr), a]
                        });
                        let mut expected: Vec<_> = raw
                            .iter()
                            .map(|v| {
                                quant(if full_range {
                                    v[0] * max
                                } else {
                                    (16.0 + 219.0 * v[0]) * scale
                                })
                            })
                            .collect();
                        for c in [1, 2] {
                            for group in [&[0, 1, 3, 4][..], &[2, 5], &[6, 7], &[8]] {
                                let mean = group.iter().map(|&i: &usize| raw[i][c]).sum::<f64>()
                                    / group.len() as f64;
                                expected.push(quant(
                                    128.0 * scale
                                        + mean * if full_range { max } else { 224.0 * scale },
                                ));
                            }
                        }
                        expected.extend(raw.iter().map(|p| quant(p[3] * max)));
                        let words: Vec<u16> = if bit_depth == 8 {
                            out.into_iter().map(u16::from).collect()
                        } else {
                            out.chunks_exact(2)
                                .map(|p| u16::from_le_bytes([p[0], p[1]]))
                                .collect()
                        };
                        assert_eq!(words, expected, "{src:?} -> {dst:?}");
                    }
                }
            }
        }
    }
}

#[test]
fn rejects_inconsistent_layouts_before_conversion() {
    let wide = ColorState {
        bit_depth: 10,
        ..RGB
    };
    assert!(matches!(
        wide.rgb_to_ycbcr_exact(1, 1, &[0, 0, 0, 0, 0, 4], YUV, Nearest),
        Err(ColorConversionError::Pixels(PixelError::Layout))
    ));
    assert!(RGB.rgb_to_ycbcr_exact(1, 1, &[0; 2], YUV, Nearest).is_err());
    assert!(RGB.rgb_to_ycbcr_exact(1, 1, &[0; 3], RGB, Nearest).is_err());
    assert!(YUV.rgb_to_ycbcr_exact(1, 1, &[0; 3], YUV, Nearest).is_err());
    assert!(
        RGB.rgb_to_ycbcr_exact(1, 1, &[0; 3], ColorState { matrix: 0, ..YUV }, Nearest)
            .is_err()
    );
    assert!(
        RGB.rgb_to_ycbcr_exact(u32::MAX, 2, &[], YUV, Nearest)
            .is_err()
    );
}

#[test]
fn matrix_contraction_is_an_explicit_choice() {
    let options = heif_pixels::SequenceColorOptions {
        version: 1,
        downsampling: Average,
        upsampling: heif_pixels::ChromaUpsampling::Bilinear,
        only_use_preferred_chroma_algorithm: true,
    };
    // These are integer values close to rounding boundaries. Together they
    // distinguish fusing blue only, fusing green first and fusing red first.
    for (matrix, bit_depth, input, ordinary, fused) in [
        (1, 8, [47u16, 176, 176], [149, 143, 64], [149, 143, 63]),
        (6, 8, [217, 123, 144], [153, 123, 173], [154, 123, 173]),
        (1, 10, [331, 156, 631], [228, 729, 578], [227, 729, 578]),
        (
            6,
            12,
            [3084, 734, 3259],
            [1724, 2914, 3018],
            [1725, 2914, 3018],
        ),
    ] {
        let src = ColorState {
            layout: PlanarRgb,
            bit_depth,
            alpha: true,
            ..RGB
        };
        let dst = ColorState {
            layout: Ycbcr444,
            matrix,
            ..src
        };
        let bytes = |values: [u16; 3]| {
            let mut out = Vec::new();
            for v in values.into_iter().chain([73]) {
                out.extend_from_slice(&v.to_le_bytes()[..if bit_depth == 8 { 1 } else { 2 }]);
            }
            out
        };
        let data = bytes(input);
        assert_eq!(
            src.convert(1, 1, &data, dst, options).unwrap(),
            bytes(ordinary)
        );
        assert_eq!(
            src.convert_libheif(1, 1, &data, dst, options).unwrap(),
            bytes(ordinary)
        );
        assert_eq!(
            src.convert_libheif_fma(1, 1, &data, dst, options).unwrap(),
            bytes(fused)
        );
    }
}
