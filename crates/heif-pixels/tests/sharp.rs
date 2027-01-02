// SPDX-License-Identifier: LGPL-3.0-or-later
#![cfg(heif_sharpyuv)]

use heif_pixels::{ChromaDownsampling, ColorLayout, ColorState, SequenceColorOptions};
use heif_pixels::{ENCODE_COLOR, Format, PixelError, SharpRgb, sharp_gbr};

#[test]
fn libheif_mode_alone_reproduces_wide_sharp_alpha_shift() {
    let src = ColorState {
        layout: ColorLayout::RgbLe,
        alpha: true,
        bit_depth: 10,
        matrix: 0,
        full_range: true,
    };
    let dst = ColorState {
        layout: ColorLayout::Ycbcr420,
        bit_depth: 12,
        matrix: 6,
        ..src
    };
    let rgb: Vec<_> = [42u16, 789, 341, 256]
        .into_iter()
        .flat_map(u16::to_le_bytes)
        .collect();
    let prefs = SequenceColorOptions {
        downsampling: ChromaDownsampling::SharpYuv,
        only_use_preferred_chroma_algorithm: true,
        ..Default::default()
    };
    let regular = src.convert(1, 1, &rgb, dst, prefs).unwrap();
    let compat = src.convert_libheif(1, 1, &rgb, dst, prefs).unwrap();
    assert_eq!(regular[..6], compat[..6]);
    assert_eq!(regular[6..], 1025u16.to_le_bytes());
    assert_eq!(compat[6..], 1028u16.to_le_bytes());

    let yuv = ColorState {
        bit_depth: 10,
        alpha: false,
        ..dst
    };
    let target = ColorState {
        bit_depth: 12,
        ..yuv
    };
    let input: Vec<_> = [17u16, 540, 39]
        .into_iter()
        .flat_map(u16::to_le_bytes)
        .collect();
    let direct = yuv.convert(1, 1, &input, target, prefs).unwrap();
    assert_eq!(direct[..2], 68u16.to_le_bytes());
    assert_ne!(
        direct,
        yuv.convert_libheif(1, 1, &input, target, prefs).unwrap()
    );
}

#[test]
fn borrowed_padded_rgb_and_fallback_planes_agree_for_all_depths() {
    for (w, h) in [(1, 1), (1, 9), (7, 1), (35, 13)] {
        for depth in [8, 10, 12, 16] {
            let unit = if depth == 8 { 1 } else { 2 };
            let sample =
                |c: usize, i: usize| ((c * 131 + i * 89 + i * i) & ((1 << depth) - 1)) as u16;
            let mut gbr = Vec::new();
            for c in [1, 2, 0] {
                for i in 0..w * h {
                    gbr.extend_from_slice(&sample(c, i).to_le_bytes()[..unit]);
                }
            }
            for format in [Format::I420, Format::I420p10, Format::I420p12] {
                let reference =
                    sharp_gbr(&gbr, w as u32, h as u32, depth, format, ENCODE_COLOR).unwrap();
                reference.validate().unwrap();
                for (packed, pad, little_endian) in [
                    (true, 0, true),
                    (true, 1, true),
                    (true, 0, false),
                    (false, 1, false),
                    (false, 0, true),
                ] {
                    let step = if packed { 4 * unit } else { unit };
                    let strides =
                        [0, 1, 2].map(|c| w * step + 8 + if packed { 0 } else { c * pad });
                    let mut storage = vec![
                        0xff;
                        pad + h * if packed {
                            strides[0]
                        } else {
                            strides.iter().sum()
                        }
                    ];
                    let starts = [0, 1, 2].map(|c| {
                        pad + if packed {
                            c * unit
                        } else {
                            h * strides[..c].iter().sum::<usize>()
                        }
                    });
                    for c in 0..3 {
                        for i in 0..w * h {
                            let p = starts[c] + i / w * strides[c] + i % w * step;
                            let value = sample(c, i);
                            let bytes = if little_endian || unit == 1 {
                                value.to_le_bytes()
                            } else {
                                value.to_be_bytes()
                            };
                            storage[p..p + unit].copy_from_slice(&bytes[..unit]);
                        }
                    }
                    let view = SharpRgb {
                        channels: starts.map(|start| &storage[start..]),
                        strides,
                        step,
                        depth,
                        little_endian,
                    };
                    let out = view
                        .convert(w as u32, h as u32, format, ENCODE_COLOR)
                        .unwrap();
                    assert_eq!(
                        out.bytes, reference.bytes,
                        "{w}x{h} {depth} {format:?} packed={packed} pad={pad} LE={little_endian}"
                    );
                }
            }
        }
    }
}

#[test]
fn rejects_short_rows_overflow_and_invalid_visible_samples() {
    let data = [0xff; 24];
    let view = SharpRgb {
        channels: [&data; 3],
        strides: [12; 3],
        step: 6,
        depth: 10,
        little_endian: true,
    };
    for bad in [
        view,
        SharpRgb {
            step: usize::MAX,
            ..view
        },
        SharpRgb {
            strides: [0; 3],
            ..view
        },
        SharpRgb {
            channels: [&data, &data[..21], &data],
            ..view
        },
    ] {
        assert!(matches!(
            bad.convert(2, 2, Format::I420, ENCODE_COLOR),
            Err(PixelError::Layout)
        ));
    }
    assert!(
        view.convert(0, u32::MAX, Format::I420, ENCODE_COLOR)
            .is_err()
    );
    assert!(view.convert(2, 2, Format::I444, ENCODE_COLOR).is_err());
}

// These odd sizes exercise the centered and multi-window prediction passes.
// Packed RGB has no alpha or final padding byte for the last load to borrow.
#[test]
fn packed_rgb_prediction_windows_match_planar_with_exact_tail() {
    for (w, h) in [(33usize, 33), (65, 65), (129, 129), (257, 257)] {
        let stride = 3 * w + 7;
        let mut rgb = vec![0xff; stride * (h - 1) + 3 * w];
        let mut gbr = vec![0; w * h * 3];
        for y in 0..h {
            for x in 0..w {
                for (channel, plane) in [2, 0, 1].into_iter().enumerate() {
                    let v = (x * 97 + y * 13 + channel * (x ^ y) * 7) as u8;
                    rgb[y * stride + 3 * x + channel] = v;
                    gbr[plane * w * h + y * w + x] = v;
                }
            }
        }
        let view = SharpRgb {
            channels: [&rgb, &rgb[1..], &rgb[2..]],
            strides: [stride; 3],
            step: 3,
            depth: 8,
            little_endian: true,
        };
        let (w, h) = (w as u32, h as u32);
        let expected = sharp_gbr(&gbr, w, h, 8, Format::I420, ENCODE_COLOR).unwrap();
        let actual = view.convert(w, h, Format::I420, ENCODE_COLOR).unwrap();
        assert_eq!(actual.bytes, expected.bytes, "{w}x{h}");
    }
}
