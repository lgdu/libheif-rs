// SPDX-License-Identifier: LGPL-3.0-or-later
//! Build one lossless fixture. Dump every layout for run.py to compare with
//! the independent C API decode and the association formula.
use heif_pixels::{
    AlphaMode, AlphaOptions, AlphaPrecision, ENCODE_COLOR, EncodeMode, Format, PlanarImage,
    WideFormat,
};
use std::{env, fs};

fn main() {
    let args: Vec<_> = env::args().collect();
    let depth: u8 = args[2].parse().unwrap();
    let alpha: u8 = args[3].parse().unwrap();
    let prem = args[4] == "1";
    let format = match args[5].as_str() {
        "400" => [Format::I400, Format::I400p10, Format::I400p12],
        "420" => [Format::I420, Format::I420p10, Format::I420p12],
        "422" => [Format::I422, Format::I422p10, Format::I422p12],
        "444" => [Format::I444, Format::I444p10, Format::I444p12],
        _ => panic!("unexpected layout"),
    }[usize::from((depth - 8) / 2)];
    assert_eq!(format.bit_depth(), depth);
    let source = PlanarImage {
        width: 64,
        height: 64,
        format,
        source_color: ENCODE_COLOR,
        bytes: fs::read("color.in").unwrap(),
    };
    let mask = fs::read("alpha.in").unwrap();
    let options = AlphaOptions {
        threads: Some(1),
        premultiplied: prem,
        ..AlphaOptions::new(EncodeMode::Lossless)
    };
    let mode = AlphaMode::from(prem);
    let target = AlphaMode::from(!prem);
    macro_rules! compare {
        ($codec:ident) => {{
            let data =
                $codec::encode_planar_with_alpha_depth(&source, &mask, alpha, options).unwrap();
            fs::write("input.heif", &data).unwrap();
            let decoded = $codec::decode_planar_with_alpha(&data).unwrap();
            assert_eq!(decoded.premultiplied, prem);
            assert_eq!(decoded.alpha_bit_depth, alpha);
            assert_eq!(decoded.color.format, format);
            assert_eq!((decoded.color.width, decoded.color.height), (64, 64));
            assert!(decoded.color.bytes == source.bytes && decoded.alpha == mask);
            let mut color = vec![0; source.bytes.len()];
            let mut coverage = vec![0; mask.len()];
            let (ci, ai, flag) =
                $codec::decode_planar_with_native_alpha_into(&data, &mut color, &mut coverage)
                    .unwrap();
            assert_eq!(
                (ci.format, ai.format.bit_depth(), flag),
                (format, alpha, prem)
            );
            assert!(color == source.bytes && coverage == mask);
            $codec::with_decoded_alpha_planes(&data, |c, a, p| {
                assert_eq!(
                    (c.format(), a.format().bit_depth(), p),
                    (format, alpha, prem)
                );
                assert!(c.to_planar().unwrap().bytes == source.bytes);
                assert!(a.to_planar().unwrap().bytes == mask);
            })
            .unwrap();
            coverage.resize(4096 * format.bytes_per_sample(), 0);
            let (ci, flag) =
                $codec::decode_planar_with_alpha_into(&data, &mut color, &mut coverage).unwrap();
            assert_eq!((ci.format, flag), (format, prem));
            assert!(color == source.bytes);
            fs::write("normalized.rust", coverage).unwrap();
            for (policy, precision, bits) in [
                ("libheif", AlphaPrecision::Libheif, depth.max(10)),
                (
                    "preserve",
                    AlphaPrecision::Preserve,
                    depth.max(10).max(alpha),
                ),
            ] {
                for (name, layout) in [("le", WideFormat::RgbaLe), ("be", WideFormat::RgbaBe)] {
                    let (mut wide, flag) =
                        $codec::decode_wide_rgba_with_precision(&data, layout, precision).unwrap();
                    assert_eq!((wide.bit_depth, wide.format, flag), (bits, layout, prem));
                    if precision == AlphaPrecision::Preserve {
                        let (default, flag) = $codec::decode_wide_rgba(&data, layout).unwrap();
                        assert_eq!(
                            (default.bit_depth, default.format, flag),
                            (bits, layout, prem)
                        );
                        assert!(default.bytes == wide.bytes);
                    }
                    fs::write(format!("{name}.{policy}"), &wide.bytes).unwrap();
                    wide.convert_alpha(mode, target).unwrap();
                    fs::write(format!("{name}.{policy}.converted"), &wide.bytes).unwrap();
                }
                if depth == 8 {
                    let mut image = $codec::decode_rgba_with_precision(&data, precision).unwrap();
                    assert_eq!(image.premultiplied, prem);
                    if precision == AlphaPrecision::Preserve {
                        let default = $codec::decode_rgba(&data).unwrap();
                        assert_eq!(default.premultiplied, prem);
                        assert!(default.rgba == image.rgba);
                    }
                    fs::write(format!("rgba.{policy}"), &image.rgba).unwrap();
                    image.convert_alpha(target).unwrap();
                    assert_eq!(image.premultiplied, !prem);
                    fs::write(format!("rgba.{policy}.converted"), &image.rgba).unwrap();
                }
            }
        }};
    }
    match args[1].as_str() {
        "avif" => compare!(heif_avif),
        "heic" => compare!(heif_heic),
        _ => panic!("unexpected codec"),
    }
}
