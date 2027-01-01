// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_pixels::{
    ChromaDownsampling, ChromaUpsampling, ColorLayout::*, ColorState, SequenceColorOptions,
};
use std::fs;

#[test]
#[ignore = "run through benchmarks/c-api/p201_color.py with libheif 1.23.7"]
fn compare_order() {
    let root = std::path::PathBuf::from(std::env::var_os("P201_DIR").unwrap());
    let options = SequenceColorOptions {
        version: 1,
        downsampling: ChromaDownsampling::Average,
        upsampling: ChromaUpsampling::Bilinear,
        only_use_preferred_chroma_algorithm: true,
    };
    // Keep precision expansion independent from matrix conversion. All
    // channel values, including alpha, run through every code from 0 to 255.
    for alpha in [false, true] {
        let src = ColorState {
            layout: PlanarRgb,
            alpha,
            bit_depth: 8,
            matrix: 6,
            full_range: true,
        };
        let input: Vec<_> = (0..3 + u32::from(alpha))
            .flat_map(|c| {
                (0..3).flat_map(move |y| (0..256).map(move |x| (x + y * 73 + c * 41) as u8))
            })
            .collect();
        for bit_depth in [10, 12] {
            for (tag, layout) in [
                (3, PlanarRgb),
                (14 + u8::from(alpha), RgbLe),
                (12 + u8::from(alpha), RgbBe),
            ] {
                let dst = ColorState {
                    layout,
                    bit_depth,
                    ..src
                };
                let data = src.convert_libheif(256, 3, &input, dst, options).unwrap();
                fs::write(
                    root.join(format!("rgb-{bit_depth}-{}-{tag}.rsraw", u8::from(alpha))),
                    data,
                )
                .unwrap();
            }
        }
    }
    for matrix in [1, 6] {
        for bit_depth in [8, 10, 12] {
            let src = ColorState {
                layout: PlanarRgb,
                alpha: false,
                bit_depth,
                matrix: 6,
                full_range: true,
            };
            let dst = ColorState {
                layout: Ycbcr444,
                matrix,
                ..src
            };
            let key = format!("fma-{matrix}-{bit_depth}");
            let input = fs::read(root.join(format!("{key}-input"))).unwrap();
            let ordinary = src.convert_libheif(257, 33, &input, dst, options).unwrap();
            let fused = src
                .convert_libheif_fma(257, 33, &input, dst, options)
                .unwrap();
            fs::write(root.join(format!("{key}-444.rsraw")), ordinary).unwrap();
            fs::write(root.join(format!("{key}-444.fused")), fused).unwrap();
        }
    }
    for (w, h) in [(1, 9), (13, 9), (35, 17), (31, 1)] {
        for bits in [8, 10, 12] {
            for mode in 0..=2 {
                let transition = mode == 2;
                let src = ColorState {
                    layout: if transition { Ycbcr420 } else { PlanarRgb },
                    alpha: transition,
                    bit_depth: if transition { 8 } else { bits },
                    matrix: if transition { 7 } else { 6 },
                    full_range: true,
                };
                let full = ColorState {
                    layout: Ycbcr444,
                    alpha: false,
                    bit_depth: bits,
                    matrix: if transition { 6 } else { 1 },
                    full_range: true,
                };
                let half = ColorState {
                    layout: Ycbcr422,
                    ..full
                };
                let key = format!("{w}-{bits}-{mode}");
                let input = fs::read(root.join(format!("{key}-input"))).unwrap();
                let mid = src.convert_libheif(w, h, &input, full, options).unwrap();
                fs::write(root.join(format!("{key}-444.rsraw")), &mid).unwrap();
                let fused = src
                    .convert_libheif_fma(w, h, &input, full, options)
                    .unwrap();
                fs::write(root.join(format!("{key}-444.fused")), &fused).unwrap();
                if transition && bits == 8 {
                    let up = ColorState {
                        layout: Ycbcr444,
                        alpha: false,
                        ..src
                    };
                    let rgb = ColorState {
                        layout: PlanarRgb,
                        ..full
                    };
                    let u = src.convert_libheif(w, h, &input, up, options).unwrap();
                    let r = up.convert_libheif(w, h, &u, rgb, options).unwrap();
                    let back = rgb.convert_libheif(w, h, &r, full, options).unwrap();
                    assert_eq!(back, mid);
                    let uf = src.convert_libheif_fma(w, h, &input, up, options).unwrap();
                    let rf = up.convert_libheif_fma(w, h, &uf, rgb, options).unwrap();
                    let bf = rgb.convert_libheif_fma(w, h, &rf, full, options).unwrap();
                    assert_eq!(uf, u);
                    assert_eq!(rf, r);
                    assert_eq!(bf, fused);
                    for (name, data) in [("up", uf), ("rgb", rf), ("back", bf)] {
                        fs::write(root.join(format!("{key}-{name}.fused")), data).unwrap();
                    }
                    fs::write(root.join(format!("{key}-up.rsraw")), u).unwrap();
                    fs::write(root.join(format!("{key}-rgb.rsraw")), r).unwrap();
                    fs::write(root.join(format!("{key}-back.rsraw")), back).unwrap();
                }
                if !transition {
                    for (name, format) in [("444", full), ("422", half)] {
                        let exact = src
                            .rgb_to_ycbcr_exact(w, h, &input, format, ChromaDownsampling::Average)
                            .unwrap();
                        fs::write(root.join(format!("{key}-{name}.exact")), exact).unwrap();
                    }
                    let direct = src.convert_libheif(w, h, &input, half, options).unwrap();
                    let combined = src
                        .convert_libheif_fma(w, h, &input, half, options)
                        .unwrap();
                    fs::write(root.join(format!("{key}-direct.fused")), combined).unwrap();
                    let staged = full.convert_libheif(w, h, &mid, half, options).unwrap();
                    fs::write(root.join(format!("{key}-direct.rsraw")), direct).unwrap();
                    fs::write(root.join(format!("{key}-staged.rsraw")), staged).unwrap();
                }
            }
        }
    }
}
