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
                if !transition {
                    let direct = src.convert_libheif(w, h, &input, half, options).unwrap();
                    let staged = full.convert_libheif(w, h, &mid, half, options).unwrap();
                    fs::write(root.join(format!("{key}-direct.rsraw")), direct).unwrap();
                    fs::write(root.join(format!("{key}-staged.rsraw")), staged).unwrap();
                }
            }
        }
    }
}
