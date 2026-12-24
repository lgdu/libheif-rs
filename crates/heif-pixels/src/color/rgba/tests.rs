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
            (Format::I400p10, 2),
            (Format::I420p10, 1),
            (Format::I422p10, 6),
            (Format::I444p10, 6),
            (Format::I444p10, 0),
            (Format::I400p12, 2),
            (Format::I420p12, 6),
            (Format::I422p12, 6),
            (Format::I444p12, 6),
            (Format::I444p12, 0),
        ] {
            let cw = w.div_ceil(fmt.chroma_divisor());
            let plane = |width: usize, factor| {
                if fmt.bit_depth() == 8 {
                    return samples(width, factor);
                }
                let max = (1 << fmt.bit_depth()) - 1;
                (0..width * 3)
                    .flat_map(|i| ((factor * i + 7) as u16 & max).to_ne_bytes())
                    .collect()
            };
            let rows = Rows([plane(w, 11), plane(cw, 71), plane(cw, 113)]);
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
        let original = view
            .to_rgba8_with_precision(Some(&alpha), false, AlphaPrecision::Libheif)
            .unwrap();
        let image = view.to_rgba8(Some(&alpha), false).unwrap();
        let max = f64::from((1u16 << fmt.bit_depth()) - 1);
        for (i, rgba) in original.rgba.chunks_exact(4).enumerate() {
            assert_eq!(rgba, &[123, 123, 123, i as u8]);
            let rounded = (((i << shift) | 3) as f64 * 255. / max).round() as u8;
            assert_eq!(&image.rgba[i * 4..i * 4 + 4], &[123, 123, 123, rounded]);
        }
    }
}

#[test]
fn default_wide_coverage_round_trips_every_original_code() {
    use crate::WideFormat;
    use Format::{I400, I400p10, I400p12};
    assert_eq!(AlphaPrecision::default(), AlphaPrecision::Preserve);
    for mask in [I400, I400p10, I400p12] {
        let max = (1u16 << mask.bit_depth()) - 1;
        for color in [I400, I400p10, I400p12] {
            let depth = mask.bit_depth().max(color.bit_depth()).max(10);
            let output_max = f64::from((1u16 << depth) - 1);
            for format in [WideFormat::RgbaLe, WideFormat::RgbaBe] {
                let mut bytes = vec![0; 8 * (usize::from(max) + 1)];
                let actual = AlphaPrecision::default()
                    .pack_wide_alpha(color, mask, format, &mut bytes, 0..=max)
                    .unwrap();
                assert_eq!(actual, depth);
                for (sample, pixel) in (0..=max).zip(bytes.chunks_exact(8)) {
                    let word = [pixel[6], pixel[7]];
                    let a = if format == WideFormat::RgbaLe {
                        u16::from_le_bytes(word)
                    } else {
                        u16::from_be_bytes(word)
                    };
                    let expected = f64::from(sample) * output_max / f64::from(max);
                    assert_eq!(a, expected.round() as u16);
                    assert_eq!(
                        (f64::from(a) * f64::from(max) / output_max).round() as u16,
                        sample
                    );
                }
            }
        }
    }
}
