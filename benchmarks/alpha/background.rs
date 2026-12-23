// SPDX-License-Identifier: LGPL-3.0-or-later
//! Consume the packed files from alpha-check and dump both RGB policies.
use heif_pixels::{
    AlphaMode, Background, CompositeImage, CompositeMode, ENCODE_COLOR, RgbaImage, WideFormat,
    WideImage,
};
use std::{env, fs};

fn main() {
    let args: Vec<_> = env::args().collect();
    let bits: u8 = args[1].parse().unwrap();
    let prem = args[2] == "1";
    let mono = args[3] == "400";
    let file = fs::read("input.heif").unwrap();
    let planar = match args[4].as_str() {
        "heic" => heif_heic::decode_planar_with_alpha(&file).unwrap(),
        "avif" => heif_avif::decode_planar_with_alpha(&file).unwrap(),
        _ => panic!("unexpected codec"),
    };
    assert_eq!(planar.premultiplied, prem);
    assert_eq!(planar.alpha_bit_depth, bits);
    assert_eq!(planar.color.format.bit_depth(), bits);
    assert_eq!(planar.color.source_color, ENCODE_COLOR);
    let mode = AlphaMode::from(prem);
    let primary = [0xf139, 0x9401, 0x1017];
    let checker = |square_size| Background::Checkerboard {
        primary,
        secondary: [0x03d2, 0x46ac, 0xffff],
        square_size,
    };

    for (name, bg) in [
        ("default", Background::CHECKERBOARD),
        ("solid", Background::Solid(primary)),
        ("checker", checker(7)),
        ("zero", checker(0)),
    ] {
        let pipeline = match planar.composite_libheif(bg).unwrap() {
            CompositeImage::Rgb8(image) => image.rgb,
            CompositeImage::Wide(image) => image.bytes,
        };
        fs::write(format!("{name}.pipeline.rust"), pipeline).unwrap();
        for (suffix, background, policy) in [
            ("over", bg, CompositeMode::SourceOver),
            ("op", bg, CompositeMode::Libheif),
            ("mono", bg.monochrome(), CompositeMode::Libheif),
        ] {
            if suffix == "mono" && !mono {
                continue;
            }
            let rgb = if bits == 8 {
                let image = RgbaImage {
                    width: 64,
                    height: 64,
                    source_color: ENCODE_COLOR,
                    rgba: fs::read("rgba.preserve").unwrap(),
                    premultiplied: prem,
                };
                let out = if policy == CompositeMode::SourceOver {
                    image.composite(background)
                } else {
                    image.composite_with_mode(background, policy)
                };
                out.unwrap().rgb
            } else {
                let render = |layout: &str, format, expected| {
                    let image = WideImage {
                        width: 64,
                        height: 64,
                        source_color: ENCODE_COLOR,
                        bit_depth: bits,
                        bytes: fs::read(format!("{layout}.preserve")).unwrap(),
                        format,
                    };
                    let out = if policy == CompositeMode::SourceOver {
                        image.composite(mode, background)
                    } else {
                        image.composite_with_mode(mode, background, policy)
                    }
                    .unwrap();
                    assert_eq!((out.format, out.bit_depth), (expected, bits));
                    out.bytes
                };
                let le = render("le", WideFormat::RgbaLe, WideFormat::RgbLe);
                let mut be = render("be", WideFormat::RgbaBe, WideFormat::RgbBe);
                for word in be.chunks_exact_mut(2) {
                    word.swap(0, 1);
                }
                assert!(le == be);
                le
            };
            fs::write(format!("{name}.{suffix}.rust"), rgb).unwrap();
        }
    }
}
