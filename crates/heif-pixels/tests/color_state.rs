// SPDX-License-Identifier: LGPL-3.0-or-later
//! Independent port of tests/conversion.cc "All conversions" in libheif 1.23.7.
use heif_pixels::{
    ChromaDownsampling as Down, ChromaUpsampling as Up, ColorConversionError, ColorLayout::*,
    ColorState, PixelError, SequenceColorOptions,
};
use std::io::{BufWriter, Write};

#[path = "color_state/edges.rs"]
mod edges;
#[path = "color_state/rounding.rs"]
mod rounding;

fn states() -> Vec<ColorState> {
    states_at(&[8, 12])
}

fn states_at(depths: &[u8]) -> Vec<ColorState> {
    let mut result = Vec::new();
    for layout in [
        Ycbcr420, Ycbcr422, Ycbcr444, PlanarRgb, RgbLe, RgbBe, Monochrome,
    ] {
        for alpha in [false, true] {
            for &bit_depth in depths {
                if layout == RgbBe && bit_depth == 8 {
                    continue;
                }
                for (matrix, full_range) in
                    [(6, true), (0, true), (0, false), (7, true), (7, false)]
                {
                    result.push(ColorState {
                        layout,
                        alpha,
                        bit_depth,
                        matrix,
                        full_range,
                    });
                    if !matches!(layout, Ycbcr420 | Ycbcr422 | Ycbcr444) {
                        break;
                    }
                }
            }
        }
    }
    result
}

fn key(s: ColorState) -> String {
    let a = u8::from(s.alpha);
    let (c, p) = match s.layout {
        Ycbcr420 => (0, 1),
        Ycbcr422 => (0, 2),
        Ycbcr444 => (0, 3),
        PlanarRgb => (1, 3),
        RgbLe if s.bit_depth == 8 => (1, 10 + a),
        RgbLe => (1, 14 + a),
        RgbBe => (1, 12 + a),
        Monochrome => (2, 0),
    };
    format!(
        "{c}:{p}:{a}:{}:{}:{}",
        s.bit_depth,
        s.matrix,
        u8::from(s.full_range)
    )
}

// Deliberately independent of the implementation's layout/stride computation.
fn planes(s: ColorState) -> Vec<(usize, usize)> {
    let mut p = match s.layout {
        Ycbcr420 => vec![(96, 1), (24, 1), (24, 1)],
        Ycbcr422 => vec![(96, 1), (48, 1), (48, 1)],
        Ycbcr444 | PlanarRgb => vec![(96, 1); 3],
        Monochrome => vec![(96, 1)],
        RgbLe | RgbBe => return vec![(96, 3 + usize::from(s.alpha))],
    };
    if s.alpha {
        p.push((96, 1));
    }
    p
}

fn fixture(s: ColorState) -> Vec<u8> {
    let mut data = vec![];
    for (i, (n, count)) in planes(s).into_iter().enumerate() {
        let value = (1u16 << (s.bit_depth - 1)) + 11 * i as u16;
        let bytes = if s.layout == RgbBe {
            value.to_be_bytes()
        } else {
            value.to_le_bytes()
        };
        for _ in 0..n * count {
            data.extend_from_slice(&bytes[..if s.bit_depth == 8 { 1 } else { 2 }]);
        }
    }
    data
}

fn components(s: ColorState, output: &[u8], opaque: bool) -> Vec<u16> {
    let mut samples = output.chunks_exact(if s.bit_depth == 8 { 1 } else { 2 });
    let mut result = Vec::new();
    for (n, count) in planes(s) {
        for i in 0..n * count {
            let p = samples.next().unwrap();
            let v = match (p.len(), s.layout) {
                (1, _) => p[0] as u16,
                (_, RgbBe) => u16::from_be_bytes([p[0], p[1]]),
                _ => u16::from_le_bytes([p[0], p[1]]),
            };
            assert!(v < 1 << s.bit_depth);
            if i < count {
                result.push(v);
            } else {
                assert_eq!(v, result[result.len() - count + i % count]);
            }
        }
    }
    assert!(samples.next().is_none() && samples.remainder().is_empty());
    if opaque && s.alpha {
        assert_eq!(result.last(), Some(&((1 << s.bit_depth) - 1)));
    }
    result
}

fn psnr(s: ColorState, target: ColorState, original: &[u16], recovered: &[u16]) {
    let rgb = |s: ColorState| matches!(s.layout, RgbLe | RgbBe | PlanarRgb);
    let lossless = (s.layout == target.layout || rgb(s) && rgb(target))
        && (s.bit_depth, s.matrix, s.full_range)
            == (target.bit_depth, target.matrix, target.full_range);
    let max = (1 << s.bit_depth) - 1;
    let mut i = 0;
    for (_, count) in planes(s) {
        let mut mse = 0.;
        for _ in 0..count {
            let reference = if s.alpha && !target.alpha && i + 1 == original.len() {
                max
            } else {
                original[i]
            };
            mse += f64::from(reference.abs_diff(recovered[i])).powi(2);
            i += 1;
        }
        let psnr = 10. * (f64::from(max).powi(2) / mse).log10();
        assert!(
            psnr >= if lossless { 100. } else { 38. },
            "{s:?} -> {target:?}: {original:?} vs {recovered:?} = {psnr} dB"
        );
    }
}

fn options(downsampling: Down, upsampling: Up, strict: bool) -> SequenceColorOptions {
    SequenceColorOptions {
        version: 1,
        downsampling,
        upsampling,
        only_use_preferred_chroma_algorithm: strict,
    }
}

// Full-range ramp, and a single-pixel pulse with a different position
// in every component. These exercise filter phases and clipped endpoints.
fn patterned(s: ColorState, line: bool) -> Vec<u8> {
    let mut out = Vec::new();
    let max = (1usize << s.bit_depth) - 1;
    for (i, (area, count)) in planes(s).into_iter().enumerate() {
        let width = if area == 96 { 12 } else { 6 };
        for j in 0..area * count {
            let (x, y, k) = (j / count % width, j / count / width, i + j % count);
            let code = if line {
                if x == k + 1 || y == k + 2 { max } else { 0 }
            } else {
                ((x * 17 + y * 29 + k * 73) % 256) * max / 255
            } as u16;
            let bytes = if s.layout == RgbBe {
                code.to_be_bytes()
            } else {
                code.to_le_bytes()
            };
            out.extend_from_slice(&bytes[..if s.bit_depth == 8 { 1 } else { 2 }]);
        }
    }
    out
}

fn record_pattern(w: &mut impl Write, s: ColorState, out: &[u8]) {
    let wide = s.bit_depth > 8;
    for b in out.chunks_exact(if wide { 2 } else { 1 }) {
        let v = if !wide {
            u16::from(b[0])
        } else if s.layout == RgbBe {
            u16::from_be_bytes([b[0], b[1]])
        } else {
            u16::from_le_bytes([b[0], b[1]])
        };
        assert!(v < (1 << s.bit_depth));
        write!(w, ",{}", v).unwrap();
    }
    writeln!(w).unwrap();
}

#[test]
fn all_conversions() {
    let states = states();
    assert_eq!(states.len(), 74);
    let mut log = std::env::var_os("P181_COLOR_EVENTS")
        .map(|p| BufWriter::new(std::fs::File::create(p).unwrap()));
    let pattern = std::env::var("P19_PATTERN").ok();
    let mut unchanged = std::env::var_os("P19_OPAQUE_EVENTS")
        .map(|p| BufWriter::new(std::fs::File::create(p).unwrap()));
    let mut counts = Vec::new();
    for (strict, d, u) in [
        (false, Down::Nearest, Up::Nearest),
        (true, Down::Nearest, Up::Nearest),
        (true, Down::Nearest, Up::Bilinear),
        (true, Down::Average, Up::Nearest),
        (true, Down::Average, Up::Bilinear),
        (true, Down::SharpYuv, Up::Nearest),
        (true, Down::SharpYuv, Up::Bilinear),
    ] {
        let mut accepted = 0;
        let mut roundtrips = 0;
        let prefs = options(d, u, strict);
        for &s in &states {
            let data = pattern
                .as_ref()
                .map_or_else(|| fixture(s), |name| patterned(s, name == "line"));
            let original = if pattern.is_none() {
                components(s, &data, false)
            } else {
                Vec::new()
            };
            for &target in &states {
                if let Some(w) = &mut log {
                    write!(
                        w,
                        "{},{},{},{},{}",
                        u8::from(strict),
                        d as u8,
                        u as u8,
                        key(s),
                        key(target)
                    )
                    .unwrap();
                }
                match s.convert(12, 8, &data, target, prefs) {
                    Ok(out) => {
                        accepted += 1;
                        let add_opaque = matches!(s.layout, Ycbcr420 | Ycbcr422 | Ycbcr444)
                            && !s.alpha
                            && target == ColorState { alpha: true, ..s };
                        let compatible = if add_opaque {
                            assert_eq!(&out[..data.len()], data);
                            let result = s.convert_libheif(12, 8, &data, target, prefs).unwrap();
                            assert_eq!(&result[data.len()..], &out[data.len()..]);
                            if pattern.is_none() {
                                assert_eq!(result, out);
                            }
                            if let Some(w) = &mut unchanged {
                                write!(
                                    w,
                                    "{},{},{},{},{}",
                                    u8::from(strict),
                                    d as u8,
                                    u as u8,
                                    key(s),
                                    key(target)
                                )
                                .unwrap();
                                record_pattern(w, target, &out);
                            }
                            result
                        } else {
                            out
                        };
                        if pattern.is_some() {
                            record_pattern(log.as_mut().unwrap(), target, &compatible);
                            continue;
                        }
                        let out = compatible;
                        let samples = components(target, &out, !s.alpha);
                        if let Some(w) = &mut log {
                            for v in samples {
                                write!(w, ",{v}").unwrap();
                            }
                            writeln!(w).unwrap();
                        }
                        match target.convert(12, 8, &out, s, prefs) {
                            Ok(back) => {
                                roundtrips += 1;
                                psnr(s, target, &original, &components(s, &back, !target.alpha));
                            }
                            Err(ColorConversionError::Pixels(e)) => panic!("{e:?}"),
                            Err(_) => assert!(strict || s.layout == Monochrome),
                        }
                    }
                    Err(ColorConversionError::Pixels(e)) => panic!("{e:?}"),
                    Err(e) => {
                        assert!(strict || target.layout == Monochrome);
                        if let Some(w) = &mut log {
                            writeln!(w, ",{e:?}").unwrap();
                        }
                    }
                }
            }
        }
        counts.push((accepted, roundtrips));
    }
    if let Some(w) = &mut log {
        w.flush().unwrap();
    }
    if let Some(w) = &mut unchanged {
        w.flush().unwrap();
    }
    if pattern.is_some() {
        return;
    }
    // Upstream permits optional skips. Pin our actual supported set,
    // including alpha-only extensions, so disappearing paths fail locally.
    assert_eq!(
        counts,
        [
            (5196, 4916),
            (5196, 4916),
            (4140, 2996),
            (4076, 2996),
            (3212, 2996),
            if cfg!(heif_sharpyuv) {
                (3236, 1892)
            } else {
                (2396, 1076)
            },
            if cfg!(heif_sharpyuv) {
                (2564, 1892)
            } else {
                (1916, 1076)
            }
        ]
    );
}

#[test]
fn odd_chroma_filters_and_strict_fallbacks() {
    let s = ColorState {
        layout: Ycbcr420,
        alpha: false,
        bit_depth: 8,
        matrix: 6,
        full_range: true,
    };
    let t = ColorState {
        layout: Ycbcr444,
        ..s
    };
    let data = [
        0, 1, 2, 3, 4, 5, 6, 7, 8, 0, 40, 80, 120, 128, 128, 128, 128,
    ];
    let o = options(Down::Average, Up::Bilinear, true);
    let out = s.convert(3, 3, &data, t, o).unwrap();
    assert_eq!(&out[..9], &data[..9]);
    assert_eq!(&out[9..18], &[0, 10, 30, 20, 30, 50, 60, 70, 90]);
    assert_eq!(&out[18..], &[128; 9]);
    let reduced = t.convert(3, 3, &out, s, o).unwrap();
    assert_eq!(&reduced[9..13], &[15, 40, 65, 90]);
    let sharp = options(Down::SharpYuv, Up::Bilinear, true);
    #[cfg(heif_sharpyuv)]
    assert_eq!(t.convert(3, 3, &out, s, sharp).unwrap().len(), data.len());
    #[cfg(not(heif_sharpyuv))]
    {
        assert!(matches!(
            t.convert(3, 3, &out, s, sharp),
            Err(ColorConversionError::Downsampling)
        ));
        let fallback = options(Down::SharpYuv, Up::Bilinear, false);
        assert_eq!(t.convert(3, 3, &out, s, fallback).unwrap(), reduced);
    }
    let gbr = ColorState { matrix: 0, ..s };
    assert!(matches!(
        gbr.convert(3, 3, &data, t, o),
        Err(ColorConversionError::Upsampling)
    ));
    let opaque = ColorState { alpha: true, ..gbr };
    let appended = gbr.convert(3, 3, &data, opaque, sharp).unwrap();
    assert_eq!(&appended[17..], &[255; 9]);
    assert_eq!(opaque.convert(3, 3, &appended, gbr, sharp).unwrap(), data);
}

#[test]
fn unassociated_rgba10_to_planar12_preserves_hidden_rgb_and_alpha() {
    let s = ColorState {
        layout: RgbBe,
        alpha: true,
        bit_depth: 10,
        matrix: 6,
        full_range: true,
    };
    let t = ColorState {
        layout: PlanarRgb,
        bit_depth: 12,
        ..s
    };
    let data: Vec<_> = [1u16, 2, 3, 0, 1023, 511, 0, 1023, 128, 256, 512, 513]
        .into_iter()
        .flat_map(u16::to_be_bytes)
        .collect();
    let o = SequenceColorOptions::default();
    let expected: Vec<_> = [4u16, 4095, 512, 8, 2045, 1025, 12, 0, 2050, 0, 4095, 2054]
        .into_iter()
        .flat_map(u16::to_le_bytes)
        .collect();
    let out = s.convert(3, 1, &data, t, o).unwrap();
    assert_eq!(out, expected);
    assert_eq!(t.convert(3, 1, &out, s, o).unwrap(), data);
    let rgb8 = ColorState {
        layout: RgbLe,
        bit_depth: 8,
        alpha: false,
        ..t
    };
    assert_eq!(
        t.convert(3, 1, &out, rgb8, o).unwrap(),
        [0, 0, 0, 255, 127, 0, 32, 64, 128]
    );
}

#[test]
fn malformed_layout_and_unsupported_state_rejection() {
    use ColorConversionError::*;
    let s = ColorState {
        layout: RgbBe,
        alpha: true,
        bit_depth: 10,
        matrix: 6,
        full_range: true,
    };
    let t = ColorState {
        layout: Ycbcr422,
        alpha: false,
        ..s
    };
    let o = SequenceColorOptions::default();
    for data in [&[0u8; 7][..], &[0u8; 9], &[0, 0, 0, 0, 0, 0, 4, 0]] {
        assert!(matches!(
            s.convert(1, 1, data, t, o),
            Err(Pixels(PixelError::Layout))
        ));
    }
    let invalid = ColorState { bit_depth: 8, ..s };
    assert!(matches!(invalid.byte_len(1, 1), Err(PixelError::Layout)));
    assert!(matches!(s.byte_len(u32::MAX, 2), Err(PixelError::Limit)));
    assert!(matches!(t.byte_len(0, 1), Err(PixelError::Limit)));
    let invalid = ColorState { matrix: 14, ..t };
    assert!(matches!(
        s.convert(1, 1, &[0; 8], invalid, o),
        Err(Pixels(PixelError::UnsupportedMatrix))
    ));
    let invalid = SequenceColorOptions { version: 2, ..o };
    assert!(matches!(
        s.convert(1, 1, &[0; 8], t, invalid),
        Err(Pixels(PixelError::Layout))
    ));
    let mono = ColorState {
        layout: Monochrome,
        ..s
    };
    assert!(matches!(
        s.convert(1, 1, &[0; 8], mono, o),
        Err(MonochromeTarget)
    ));
}

#[test]
fn primaries_use_the_requested_matrix_even_under_transparent_pixels() {
    let src = ColorState {
        layout: RgbLe,
        bit_depth: 8,
        alpha: true,
        matrix: 6,
        full_range: true,
    };
    let rgba = [255, 0, 0, 0, 0, 255, 0, 128, 0, 0, 255, 255];
    // Full-range Y, Cb and Cr codes for red, green and blue. Matrix 2
    // resolves to BT.601. Hidden red must not be premultiplied away.
    let bt601 = [76, 150, 29, 85, 44, 255, 255, 21, 107];
    for (matrix, expected) in [
        (1, [54, 182, 18, 99, 30, 255, 255, 12, 116]),
        (2, bt601),
        (6, bt601),
        (7, [54, 179, 22, 98, 30, 255, 255, 15, 114]),
        (9, [67, 173, 15, 92, 36, 255, 255, 11, 118]),
    ] {
        let target = ColorState {
            layout: Ycbcr444,
            matrix,
            ..src
        };
        let out = src
            .convert(3, 1, &rgba, target, SequenceColorOptions::default())
            .unwrap();
        assert_eq!(&out[..9], &expected, "matrix {matrix}");
        assert_eq!(&out[9..], &[0, 128, 255]);
    }
}

#[test]
fn one_pixel_axes_keep_subsampled_gbr_edges_and_unscaled_coverage() {
    let gbr = ColorState {
        layout: Ycbcr420,
        bit_depth: 8,
        alpha: false,
        matrix: 0,
        full_range: true,
    };
    let rgb = ColorState {
        layout: RgbLe,
        alpha: true,
        ..gbr
    };
    let nearest = options(Down::Nearest, Up::Nearest, true);
    for (w, h) in [(3, 1), (1, 3)] {
        let data = [20, 21, 22, 10, 13, 30, 33];
        let out = gbr.convert(w, h, &data, rgb, nearest).unwrap();
        assert_eq!(out, [30, 20, 10, 255, 30, 21, 10, 255, 33, 22, 13, 255]);
        assert_eq!(rgb.convert(w, h, &out, gbr, nearest).unwrap(), data);
    }
    let limited = ColorState {
        layout: Ycbcr422,
        matrix: 9,
        full_range: false,
        ..rgb
    };
    let wide = ColorState {
        layout: RgbBe,
        bit_depth: 10,
        ..rgb
    };
    let data = [16, 126, 235, 128, 128, 128, 128, 128, 128, 0, 100, 255];
    let out = limited
        .convert(1, 3, &data, wide, SequenceColorOptions::default())
        .unwrap();
    let expected =
        [0u16, 0, 0, 0, 518, 518, 518, 401, 1023, 1023, 1023, 1023].map(u16::to_be_bytes);
    assert_eq!(out, expected.as_flattened());
    let limit = heif_pixels::MAX_PIXELS;
    assert_eq!(wide.byte_len(1, limit).unwrap(), 8 * limit as usize);
    assert!(matches!(
        wide.byte_len(limit + 1, 1),
        Err(PixelError::Limit)
    ));
    assert!(matches!(
        wide.convert(65536, 65536, &[], gbr, nearest),
        Err(ColorConversionError::Pixels(PixelError::Limit))
    ));
}
