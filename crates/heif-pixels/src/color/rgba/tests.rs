// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;
use crate::{ENCODE_COLOR, Planes};

struct Rows([Vec<u8>; 3]);

impl Planes for Rows {
    fn row(&self, plane: usize, row: usize) -> &[u8] {
        let stride = self.0[plane].len() / 3;
        &self.0[plane][row * stride..(row + 1) * stride]
    }
}

#[test]
fn rgba_interleaves_rows_and_scalar_tails_without_changing_rgb_or_alpha() {
    for w in (1..=65usize).chain([97, 127, 128, 129, 321]) {
        let samples =
            |width: usize, factor| (0..width * 3).map(|i| (factor * i + 7) as u8).collect();
        let mask = Rows([samples(w, 37), vec![], vec![]]);
        let alpha = PlaneView::new(&mask, w as u32, 3, ENCODE_COLOR, Format::I400);
        for (fmt, matrix) in [
            (Format::I400, 2),
            (Format::I420, 1),
            (Format::I420, 6),
            (Format::I422, 6),
            (Format::I444, 6),
            (Format::I444, 0),
        ] {
            let cw = w.div_ceil(fmt.chroma_divisor());
            let rows = Rows([samples(w, 11), samples(cw, 71), samples(cw, 113)]);
            for full_range in [false, true] {
                let color = Nclx {
                    matrix,
                    full_range,
                    ..ENCODE_COLOR
                };
                let rgb = super::super::rgb(&rows, w, 3, color, fmt).unwrap();
                let view = PlaneView::new(&rows, w as u32, 3, color, fmt);
                for alpha_view in [Some(&alpha), None] {
                    let image = view.to_rgba8(alpha_view, alpha_view.is_some()).unwrap();
                    assert_eq!(image.rgba.len(), w * 3 * 4);
                    assert_eq!(image.premultiplied, alpha_view.is_some());
                    for (i, pixel) in image.rgba.chunks_exact(4).enumerate() {
                        assert_eq!(&pixel[..3], &rgb[i * 3..i * 3 + 3]);
                        assert_eq!(pixel[3], alpha_view.map_or(255, |_| mask.0[0][i]));
                    }
                }
            }
        }
    }
}

#[test]
fn rejects_short_alpha_rows_before_vector_reads() {
    let good = Rows([vec![0; 32 * 3], vec![], vec![]]);
    let short = Rows([vec![0; 31 * 3], vec![], vec![]]);
    let view = PlaneView::new(&good, 32, 3, ENCODE_COLOR, Format::I400);
    let mask = PlaneView::new(&short, 32, 3, ENCODE_COLOR, Format::I400);
    assert!(matches!(
        view.to_rgba8(Some(&mask), false),
        Err(PixelError::Layout)
    ));
}

#[test]
fn mixed_coverage_repeats_high_bits_and_truncates_low_bits() {
    use Format::{I400, I400p10, I400p12};
    for value in 0..=4095 {
        let byte = value & 255;
        let ten = value & 1023;
        assert_eq!(I400.rescale_alpha(byte, I400p10), byte * 4 + byte / 64);
        assert_eq!(I400.rescale_alpha(byte, I400p12), byte * 16 + byte / 16);
        assert_eq!(I400p10.rescale_alpha(ten, I400), ten / 4);
        assert_eq!(I400p10.rescale_alpha(ten, I400p12), ten * 4 + ten / 256);
        assert_eq!(I400p12.rescale_alpha(value, I400), value / 16);
        assert_eq!(I400p12.rescale_alpha(value, I400p10), value / 4);
        // Moving 12-bit alpha to an 8-bit base first loses four low bits.
        assert_eq!(
            I400p12.wide_alpha(value, I400),
            value / 16 * 4 + value / 1024
        );
    }
}

#[test]
fn high_depth_coverage_is_reduced_before_interleaving() {
    // 4:2:0 widths exercise both whole AVX2 blocks and the scalar tail.
    let width = 67usize;
    let rows = Rows([
        vec![123; width * 3],
        vec![128; width.div_ceil(2) * 3],
        vec![128; width.div_ceil(2) * 3],
    ]);
    let view = PlaneView::new(&rows, width as u32, 3, ENCODE_COLOR, Format::I420);
    for fmt in [Format::I400p10, Format::I400p12] {
        let shift = fmt.bit_depth() - 8;
        let mask = Rows([
            (0..width * 3)
                .flat_map(|i| (((i as u16) << shift) | 3).to_ne_bytes())
                .collect(),
            vec![],
            vec![],
        ]);
        let alpha = PlaneView::new(&mask, width as u32, 3, ENCODE_COLOR, fmt);
        let image = view.to_rgba8(Some(&alpha), false).unwrap();
        for (i, rgba) in image.rgba.chunks_exact(4).enumerate() {
            assert_eq!(rgba, &[123, 123, 123, i as u8]);
        }
    }
}
