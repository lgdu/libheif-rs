// SPDX-License-Identifier: LGPL-3.0-or-later
//! Typed counterparts of libheif 1.23.7 conversion.cc and
//! conversion_operator_contract.cc. Exercise the actual render entry point.
use super::*;
use crate::image::background;
use heif_pixels::{Background, PlanarInfo};

fn settings() -> Settings {
    // SAFETY: the null pointer requests the current defaults.
    unsafe { Settings::read(std::ptr::null(), "dav1d", true, false) }
        .ok()
        .unwrap()
}

fn frame(size: (u32, u32), chroma: i32, depth: u8, matrix: u16, codes: [u16; 3]) -> Native {
    let (width, height) = size;
    let format = format(chroma, depth).unwrap();
    let mut bytes = Vec::new();
    for (plane, code) in codes.iter().enumerate().take(format.plane_count()) {
        let n = if plane == 0 {
            width as usize * height as usize
        } else {
            (width as usize).div_ceil(format.chroma_divisor())
                * (height as usize).div_ceil(format.chroma_divisor_y())
        };
        let word = code.to_le_bytes();
        bytes.extend(word[..format.bytes_per_sample()].repeat(n));
    }
    assert_eq!(
        bytes.len(),
        PlanarInfo::required_bytes(width, height, format).unwrap()
    );
    let image = PlanarImage {
        width,
        height,
        format,
        bytes,
        source_color: Nclx {
            matrix,
            ..ENCODE_COLOR
        },
    };
    image.validate().unwrap();
    Native::new(image)
}

fn code(plane: &Plane, i: usize) -> u16 {
    if plane.range == 8 {
        u16::from(plane.pixels[i])
    } else {
        u16::from_ne_bytes([plane.pixels[2 * i], plane.pixels[2 * i + 1]])
    }
}

#[test]
fn plan_independent_alpha_depths() {
    let opt = settings();
    for (line, depth, alpha, chroma) in [(1050, 10, 8, 11), (1063, 8, 10, 11), (1076, 10, 8, 3)] {
        let source = frame((8, 4), 3, depth, 0, [64, 192, 128]);
        let mask = frame((8, 4), 0, alpha, 6, [200; 3]);
        let out = render(
            source.view(),
            Some(mask.view()),
            false,
            RGB,
            chroma,
            &opt,
            true,
        )
        .unwrap();
        assert_eq!((out.colorspace, out.chroma), (RGB, chroma));
        eprintln!("p173 {line}=color{depth}-alpha{alpha}-chroma{chroma}");
    }
    sdr_selection();
}

// conversion.cc:1838. The public decode path selects SDR reduction only
// if a component exceeds 8 bits. In addition to checking RGB bytes, pass
// signed components as a witness: to_sdr8 explicitly rejects them, so the
// uniform signed input can only succeed if the converter is bypassed.
fn sdr_selection() {
    use crate::image::unci::with_settings;
    use heif_core::uncompressed::{Layout, SampleFormat};
    let mut opt = settings();
    opt.convert_hdr_to_8bit = true;
    let mut layout = Layout::rgb(8, false);
    for bits in [16, 8] {
        layout.components[2].depth = bits;
        let mut raw = layout.blank(8, 4).unwrap();
        raw.planes[0].fill(42);
        raw.planes[1].fill(97);
        raw.planes[2] = if bits == 16 {
            0x6405u16.to_le_bytes().repeat(32)
        } else {
            vec![100; 32]
        };
        let out = with_settings(raw, RGB, 3, &opt).ok().unwrap();
        for (c, expected) in [(3, 42), (4, 97), (5, 100)] {
            let (data, stride, range, w, h) = out.plane(c).unwrap();
            assert_eq!((range, w, h), (8, 8, 4));
            for y in 0..4 {
                assert_eq!(&data[y * stride..y * stride + 8], &[expected; 8]);
            }
        }
        eprintln!("p173 1838=RGB-8-8-{bits}");
    }
    layout.components[2].format = SampleFormat::Signed;
    for bits in [8, 16] {
        layout.components[2].depth = bits;
        let raw = layout.blank(8, 4).unwrap();
        assert!(raw.to_sdr8().is_err());
        assert_eq!(with_settings(raw, RGB, 3, &opt).is_ok(), bits == 8);
        eprintln!("p173 1838=signed-{bits}");
    }
}

#[test]
fn convert_independent_alpha_depths() {
    let opt = settings();
    for (line, depth, alpha) in [(1095, 10, 8), (1134, 8, 10)] {
        let factor = 1 << (depth - 8);
        let source = frame(
            (8, 4),
            3,
            depth,
            0,
            [64 * factor, 192 * factor, 128 * factor],
        );
        let mask = frame((8, 4), 0, alpha, 6, [200 << (alpha - 8); 3]);
        let out = render(source.view(), Some(mask.view()), false, RGB, 11, &opt, true).unwrap();
        assert_eq!(out.planes[0].pixels, [128, 64, 192, 200].repeat(32));
        eprintln!("p173 {line}=color{depth}-alpha{alpha}");
        if depth == 10 {
            let yuv = render(source.view(), Some(mask.view()), false, YUV, 1, &opt, true).unwrap();
            assert_eq!(yuv.planes[3].range, 10);
            for i in 0..32 {
                assert_eq!(code(&yuv.planes[3], i), 803);
            }
        }
    }
    #[cfg(heif_sharpyuv)]
    {
        use crate::{
            encode::{options::EncodingOptions, pixels::prepare},
            encoder::Encoder,
        };
        // Use the real SharpYUV encoder conversion path. It widens alpha
        // independently of the RGB planes and does not depend on a decoder.
        let planes = [(3, 512u16), (4, 256), (5, 768), (6, 200)].map(|(channel, value)| {
            let alpha = channel == 6;
            Plane {
                channel,
                width: 64,
                height: 64,
                range: if alpha { 8 } else { 10 },
                bits: if alpha { 8 } else { 16 },
                pixels: if alpha {
                    vec![value as u8; 4096]
                } else {
                    value.to_ne_bytes().repeat(4096)
                },
            }
        });
        let image = crate::image::Image::new(Output {
            colorspace: RGB,
            chroma: 3,
            nclx: None,
            premultiplied: false,
            planes: planes.into(),
        })
        .unwrap();
        let mut options = EncodingOptions::default();
        options.color_conversion_options.down = 3;
        options.color_conversion_options.up = 2;
        options.color_conversion_options.only_preferred = 1;
        let mut encoder = Encoder::new(1);
        encoder.chroma = "420";
        let (color, alpha) = prepare(&image, &encoder, &options, None).ok().unwrap();
        let alpha = alpha.unwrap();
        assert_eq!(
            (
                color.format.chroma_id(),
                color.format.bit_depth(),
                alpha.format.bit_depth()
            ),
            (1, 10, 10)
        );
        assert_eq!(alpha.bytes, 803u16.to_le_bytes().repeat(4096));
        eprintln!("p173 1186=sharp-64x64");
    }
}

#[test]
fn composite_luma_and_checkerboard() {
    let opt = settings();
    for (line, source, target, depth, checker) in [
        (1483, 1, 1, 8, false),
        (1507, 1, 1, 10, false),
        (1531, 3, 3, 8, true),
        (1563, 1, 10, 8, false),
        (1588, 0, 0, 8, false),
        (1611, 0, 0, 10, false),
        (1634, 0, 10, 8, false),
        (1656, 0, 0, 8, true),
    ] {
        let mid = 1 << (depth - 1);
        let y = 100 << (depth - 8);
        let src = frame((16, 8), source, depth, 6, [y, mid, mid]);
        let mask = frame((16, 8), 0, depth, 6, [mid; 3]);
        let bg = if checker {
            Background::Checkerboard {
                primary: [65535; 3],
                secondary: [0; 3],
                square_size: 8,
            }
        } else {
            Background::Solid([65535; 3])
        };
        let result =
            background::render(src.view(), Some(mask.view()), false, target, bg, &opt).unwrap();
        assert_eq!(result.chroma, target);
        assert_eq!(
            result.colorspace,
            match target {
                0 => MONO,
                10 => RGB,
                _ => YUV,
            }
        );
        assert!(result.planes.iter().all(|p| p.channel != 6));
        let p = &result.planes[0];
        assert_eq!(p.range, i32::from(depth));
        for i in 0..128 {
            let max = (1u32 << depth) - 1;
            let background = if checker && (i % 16 < 8) { 0 } else { max };
            let expected = ((u32::from(y) * u32::from(mid) + background * (max - u32::from(mid)))
                >> depth) as u16;
            let tolerance = if source == 0 {
                0
            } else if depth == 10 {
                3
            } else {
                2
            };
            let n = if target == 10 { 3 } else { 1 };
            for j in 0..n {
                assert!(code(p, n * i + j).abs_diff(expected) <= tolerance);
            }
        }
        eprintln!("p173 {line}=src{source}-dst{target}-depth{depth}-checker{checker}");
    }
    let src = frame((16, 8), 0, 8, 6, [100; 3]);
    let mask = frame((16, 8), 0, 8, 6, [0; 3]);
    let result = background::render(
        src.view(),
        Some(mask.view()),
        false,
        0,
        Background::Solid([65535, 0, 0]),
        &opt,
    )
    .unwrap();
    assert_eq!(result.planes[0].pixels, [((76 * 255u16) >> 8) as u8; 128]);
    eprintln!("p173 1682=BT601-red");
}

#[test]
fn reject_contradictory_output_states() {
    let mut spec = OutputSpec {
        colorspace: YUV,
        chroma: 1,
        size: (16, 8),
        range: 8,
        alpha: None,
    };
    let opt = settings();
    let src = frame(spec.size, 1, 8, 6, [128; 3]);
    let mask = frame(spec.size, 0, 8, 6, [255; 3]);
    let mut good = render(src.view(), None, false, YUV, 1, &opt, false).unwrap();
    let extra = render(src.view(), Some(mask.view()), false, YUV, 1, &opt, false).unwrap();
    assert!(spec.check(Some(&good)).is_ok());
    eprintln!("p173 583=valid");
    assert!(spec.check(None).is_err());
    eprintln!("p173 587=none");
    spec.chroma = 0;
    good.chroma = 0;
    assert!(spec.check(Some(&good)).is_err());
    eprintln!("p173 591=mono-with-chroma");
    spec.chroma = 1;
    good.chroma = 1;
    assert!(spec.check(Some(&extra)).is_err());
    spec.alpha = Some(8);
    assert!(spec.check(Some(&extra)).is_ok());
    eprintln!("p173 604=extra");
    assert!(spec.check(Some(&good)).is_err());
    eprintln!("p173 611=missing");
    spec.alpha = None;
    spec.range = 10;
    assert!(spec.check(Some(&good)).is_err());
    good.planes[0].range = 10;
    assert!(spec.check(Some(&good)).is_err());
    eprintln!("p173 615=mixed");
    good.planes[0].range = 8;
    spec.range = 8;
    for (cs, ch) in [(YUV, 2), (RGB, 3), (YUV, 0)] {
        spec.colorspace = cs;
        spec.chroma = ch;
        assert!(spec.check(Some(&good)).is_err());
        eprintln!("p173 624=cs{cs}-ch{ch}");
    }
    let mut rgb = render(src.view(), None, false, RGB, 3, &opt, false).unwrap();
    rgb.planes[2].width *= 2;
    rgb.planes[2].height *= 2;
    spec.colorspace = RGB;
    spec.chroma = 3;
    assert!(spec.check(Some(&rgb)).is_err());
    eprintln!("p173 629=larger");
}

#[test]
fn rgb_to_yuv_only_planar_targets() {
    let opt = settings();
    for depth in [8, 10] {
        let src = frame((12, 8), 3, depth, 0, [100; 3]);
        for ch in [1, 2, 3, 0, 10, 11, 14, 13] {
            let out = render(src.view(), None, false, YUV, ch, &opt, true);
            assert_eq!(out.is_ok(), matches!(ch, 1..=3));
            if let Ok(out) = out {
                assert_eq!((out.colorspace, out.chroma), (YUV, ch));
            }
        }
    }
}

const CHROMAS: [i32; 10] = [0, 1, 2, 3, 10, 11, 12, 13, 14, 15];

#[test]
fn every_success_returns_requested_format() {
    let mut opt = settings();
    for input in [0, 1, 2, 3] {
        for depth in [8, 10, 12] {
            let frame = frame((7, 5), input, depth, 6, [128; 3]);
            for cs in [YUV, RGB, MONO] {
                for ch in CHROMAS {
                    for reduce in [false, true] {
                        opt.convert_hdr_to_8bit = reduce;
                        if let Ok(out) = render(frame.view(), None, false, cs, ch, &opt, false) {
                            assert_eq!((out.colorspace, out.chroma), (cs, ch));
                            assert!(matches!(
                                (cs, ch),
                                (YUV, 1..=3) | (RGB, 3 | 10..=15) | (MONO, 0)
                            ));
                            assert_eq!((out.planes[0].width, out.planes[0].height), (7, 5));
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn declared_plane_shapes_match_operator_results() {
    let mut opt = settings();
    let mut count = 0;
    let mut routes = std::collections::BTreeSet::new();
    for size in [(18, 10), (7, 5)] {
        for (src, identity) in [(0, false), (1, false), (2, false), (3, false), (3, true)] {
            for depth in [8, 10, 12] {
                let image = frame(
                    size,
                    src,
                    depth,
                    if identity { 0 } else { 6 },
                    [90, 120, 135],
                );
                for ad in [None, Some(8), Some(10), Some(12)] {
                    let mask = ad.map(|d| frame(size, 0, d, 6, [123; 3]));
                    for (only, up, down) in [(false, 1, 1), (true, 1, 1), (true, 2, 2)] {
                        opt.only_preferred = only;
                        opt.upsampling = up;
                        opt.downsampling = down;
                        for ch in CHROMAS {
                            let cs = match ch {
                                0 => MONO,
                                1..=3 => YUV,
                                _ => RGB,
                            };
                            if cs == MONO && src != 0 {
                                continue;
                            }
                            let out = render(
                                image.view(),
                                mask.as_ref().map(Native::view),
                                false,
                                cs,
                                ch,
                                &opt,
                                identity,
                            )
                            .unwrap();
                            let packed = ch >= 10;
                            let expected = if packed {
                                1
                            } else {
                                (if cs == MONO { 1 } else { 3 }) + usize::from(mask.is_some())
                            };
                            assert_eq!(out.planes.len(), expected);
                            for plane in out.planes {
                                let (w, h) = if plane.channel == 1 || plane.channel == 2 {
                                    (
                                        if ch == 3 { size.0 } else { size.0.div_ceil(2) },
                                        if ch == 1 { size.1.div_ceil(2) } else { size.1 },
                                    )
                                } else {
                                    size
                                };
                                assert_eq!((plane.width, plane.height), (w, h));
                                assert_eq!(
                                    plane.pixels.len(),
                                    (w * h) as usize * (plane.bits as usize / 8)
                                );
                            }
                            count += 1;
                            routes.insert((src, identity, cs, ch));
                        }
                    }
                }
            }
        }
    }
    assert!(routes.len() >= 25 && count >= 2000);
}

// conversion.cc enumerates the algorithms only when the strict flag is set.
fn conversion_preferences() -> impl Iterator<Item = Settings> {
    [
        (false, 1, 1),
        (true, 1, 1),
        (true, 1, 2),
        (true, 2, 1),
        (true, 2, 2),
        (true, 3, 1),
        (true, 3, 2),
    ]
    .into_iter()
    .map(|(only, down, up)| {
        let mut opt = settings();
        opt.only_preferred = only;
        opt.downsampling = down;
        opt.upsampling = up;
        opt
    })
}

#[test]
fn reject_unsupported_matrices() {
    for mut opt in conversion_preferences() {
        let count = unsupported_cases(&mut opt);
        assert_eq!(count, 1728);
        eprintln!("p173 554={} 576={count} 578={count}", opt.only_preferred);
        if opt.only_preferred {
            eprintln!("p173 560={} 563={}", opt.downsampling, opt.upsampling);
        }
    }
}

// conversion.cc:576–585 eliminates RGB/mono, default profiles, and
// equal (matrix, range) pairs. Each side has 3 × 2 × 2 × 2 × 2 states.
fn unsupported_cases(opt: &mut Settings) -> usize {
    let mut states = Vec::new();
    for ch in 1..=3 {
        for alpha in [false, true] {
            for depth in [8, 12] {
                for matrix in [11, 14] {
                    for full_range in [true, false] {
                        let profile = Nclx {
                            primaries: 1,
                            transfer: 7,
                            matrix,
                            full_range,
                        };
                        states.push((ch, alpha, depth, profile));
                    }
                }
            }
        }
    }
    assert_eq!(states.len(), 48);
    let mut count = 0;
    for &(src, has_alpha, depth, from) in &states {
        let mid = 1 << (depth - 1);
        let mut image = frame((12, 8), src, depth, from.matrix, [mid, mid + 11, mid + 22]);
        image.0.source_color = from;
        let alpha = has_alpha.then(|| frame((12, 8), 0, depth, 6, [mid + 33; 3]));
        let opaque = frame((12, 8), 0, depth, 6, [2 * mid - 1; 3]);
        for &(dst, want_alpha, bits, to) in &states {
            if from == to {
                continue;
            }
            opt.profile = Some(to);
            opt.convert_hdr_to_8bit = bits == 8 && depth > 8;
            // The renderer takes a separate alpha view, supplied only for
            // targets with alpha. Test the requested color depth directly
            // too, including 8 -> 12, which render() cannot request.
            let mask = want_alpha.then(|| alpha.as_ref().unwrap_or(&opaque).view());
            let target = format(dst, bits).unwrap();
            assert!(to_yuv(&image.view(), target, to, opt).is_err());
            assert!(matches!(
                render(image.view(), mask, false, YUV, dst, opt, false),
                Err(Failure::Conversion | Failure::UnsupportedFeature)
            ));
            count += 1;
        }
    }
    count
}

// 12x8 test image from conversion.cc. A constant plane has the same
// per-sample error and RMSE. 20 log10(max / RMSE) >= 38.
#[test]
fn color_matrix_roundtrips() {
    for mut opt in conversion_preferences() {
        let count = roundtrip_cases(&mut opt);
        assert_eq!(
            count,
            match opt.downsampling {
                3 if cfg!(heif_sharpyuv) => 94,
                3 => 38,
                _ => 182,
            }
        );
        eprintln!("p173 504={} 526={count} 528={count}", opt.only_preferred);
        if opt.only_preferred {
            eprintln!("p173 510={} 513={}", opt.downsampling, opt.upsampling);
        }
    }
}

fn roundtrip_cases(opt: &mut Settings) -> usize {
    let mut count = 0;
    for depth in [8u8, 12] {
        let mid = 1u16 << (depth - 1);
        let codes = [mid, mid + 11, mid + 22];
        for src in 1..=3 {
            for matrix in [0, 6, 7] {
                // GBR in Rust is a full-resolution RGB layout.
                if matrix == 0 && src != 3 {
                    continue;
                }
                for full in [false, true] {
                    if matrix == 0 && !full {
                        continue;
                    }
                    let mut image = frame((12, 8), src, depth, matrix, codes);
                    image.0.source_color.full_range = full;
                    let alpha = frame((12, 8), 0, depth, 6, [mid + 33; 3]);
                    for dst in 1..=3 {
                        for output in [0, 6, 7] {
                            if output == 0 && dst != 3 {
                                continue;
                            }

                            opt.profile = Some(Nclx {
                                matrix: output,
                                ..ENCODE_COLOR
                            });
                            let cs = if output == 0 { RGB } else { YUV };
                            let converted = render(
                                image.view(),
                                Some(alpha.view()),
                                false,
                                cs,
                                dst,
                                opt,
                                matrix == 0,
                            );
                            if dst != 3
                                && !(cfg!(heif_sharpyuv) && dst == 1)
                                && opt.downsampling == 3
                                && (src != dst || image.0.source_color != opt.profile.unwrap())
                            {
                                assert!(converted.is_err());
                                continue;
                            }
                            let converted = converted.unwrap();
                            let a = &converted.planes[3];
                            assert_eq!(a.channel, 6);
                            assert!((0..96).all(|i| code(a, i) == mid + 33));
                            let packed = crate::image::Image::new(converted).unwrap();
                            let channels = if output == 0 { [4, 5, 3] } else { [0, 1, 2] };
                            let back = Native::new(
                                crate::encode::pixels::collect(
                                    &packed,
                                    &channels,
                                    dst,
                                    opt.profile.unwrap(),
                                )
                                .ok()
                                .unwrap(),
                            );
                            let back_color = opt.profile.unwrap();
                            opt.profile = Some(image.0.source_color);
                            let back = render(
                                back.view(),
                                None,
                                false,
                                if matrix == 0 { RGB } else { YUV },
                                src,
                                opt,
                                output == 0,
                            );
                            if src != 3
                                && !(cfg!(heif_sharpyuv) && src == 1)
                                && opt.downsampling == 3
                                && (src != dst || image.0.source_color != back_color)
                            {
                                assert!(back.is_err());
                                continue;
                            }
                            let back = back.unwrap();
                            count += 1;
                            for p in back.planes {
                                let i = if matrix == 0 {
                                    [2, 0, 1][(p.channel - 3) as usize]
                                } else {
                                    p.channel as usize
                                };
                                let max = (1u16 << depth) - 1;
                                for j in 0..(p.width * p.height) as usize {
                                    let v = code(&p, j);
                                    if src == dst
                                        && matrix == output
                                        && full == ENCODE_COLOR.full_range
                                    {
                                        assert_eq!(v, codes[i]);
                                    }
                                    assert!(
                                        f64::from(v.abs_diff(codes[i]))
                                            <= f64::from(max) * 10.0_f64.powf(-1.9),
                                        "src {src} matrix {matrix} full {full} -> {dst} {output}, bpp {depth}, {v} vs {}",
                                        codes[i]
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    count
}

#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
#[test]
fn rgb24_large_row_offset() {
    // Exercise an actual offset above INT32_MAX without allocating an
    // additional gigapixel YUV frame. Linux calloc leaves untouched pages
    // uncommitted. The reference uses the first and last red and blue rows.
    let stride = (32767usize * 3).next_multiple_of(16) * 32766;
    assert!(stride > i32::MAX as usize);
    let mut rgb = vec![0u8; stride + 6];
    rgb[..6].copy_from_slice(&[255, 0, 0, 255, 0, 0]);
    rgb[stride..].copy_from_slice(&[0, 0, 255, 0, 0, 255]);
    let big = heif_pixels::rgb_to_i420_strided(&rgb, 2, 2, stride).unwrap();
    let small =
        heif_pixels::rgb_to_i420(&[255, 0, 0, 255, 0, 0, 0, 0, 255, 0, 0, 255], 2, 2).unwrap();
    assert_ne!(big.as_bytes()[0], big.as_bytes()[2]);
    assert_eq!(big.as_bytes(), small.as_bytes());
}
