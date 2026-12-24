// SPDX-License-Identifier: LGPL-3.0-or-later
//! Independent coded primaries and their optional monochrome auxiliaries.
use heif_avif::{AlphaPrecision, Format, PlanarImage, WideFormat};
use heif_core::{GridTransform, ImageIndex, Orientation, grid_crop, mux_image_with_transforms};
use std::{env, fs};

#[allow(unused_imports, unused_macros)]
mod planes;

fn coded(file: &[u8], index: &ImageIndex<'_>, id: u32) {
    let packet = ImageIndex::parse(file).unwrap().primary().unwrap();
    let item = index.resolve(id).unwrap();
    assert!(item.data == packet.data);
    assert_eq!(item.av1_config, packet.av1_config);
    assert_eq!(item.hevc_config, packet.hevc_config);
}

fn fixtures(args: &[String], encode: impl Fn(&PlanarImage) -> Vec<u8>) {
    use GridTransform::{Crop, Mirror, Rotate};
    let image = planes::input(args);
    let color = encode(&image);
    let bits = args[8].parse().unwrap();
    let mask = (bits != 0).then(|| {
        encode(&PlanarImage {
            width: image.width,
            height: image.height,
            format: match bits {
                8 => Format::I400,
                10 => Format::I400p10,
                12 => Format::I400p12,
                _ => panic!("alpha depth"),
            },
            source_color: image.source_color,
            bytes: fs::read("mask").unwrap(),
        })
    });
    let prem = args[9] == "1";
    let write = |name: &str, transforms: &[GridTransform]| {
        let file = mux_image_with_transforms(&color, mask.as_deref(), prem, transforms).unwrap();
        let index = ImageIndex::parse(&file).unwrap();
        let id = index.primary_id();
        coded(&color, &index, id);
        let aux = index.alpha_image_id(id).unwrap();
        assert_eq!(mask.is_some(), aux.is_some());
        if let Some(mask) = &mask {
            coded(mask, &index, aux.unwrap());
        }
        fs::write(format!("{name}.heif"), file).unwrap();
    };
    for exif in 1..=8 {
        let transforms = GridTransform::from_exif_orientation(exif).unwrap();
        write(&exif.to_string(), transforms);
    }
    let crop = Crop {
        left: 3,
        top: 5,
        width: 87,
        height: 53,
    };
    write("crop-first", &[crop, Rotate(1), Mirror(0)]);
    write(
        "rotate-first",
        &[
            Rotate(1),
            Crop {
                left: 3,
                top: 5,
                width: 53,
                height: 87,
            },
            Mirror(1),
        ],
    );
}

fn describe(index: &ImageIndex<'_>, id: u32) {
    let item = index.resolve(id).unwrap();
    let (ops, crop_index) = index.coded_transforms(id).unwrap();
    let (mut w, mut h) = (item.width, item.height);
    let count = ops.len() + usize::from(item.clean_aperture.is_some());
    print!("{w} {h} {count}");
    for i in 0..=ops.len() {
        if let Some(aperture) = item.clean_aperture.filter(|_| i == crop_index) {
            let (x, y, cw, ch) = grid_crop(w, h, aperture).unwrap();
            print!(" c{x},{y},{cw},{ch}");
            (w, h) = (cw, ch);
        }
        match ops.get(i) {
            Some(Orientation::Rotate(n)) => {
                print!(" r{}", u16::from(*n) * 90);
                if n % 2 == 1 {
                    std::mem::swap(&mut w, &mut h);
                }
            }
            Some(Orientation::Mirror(n)) => print!(" m{n}"),
            None => (),
        }
    }
    println!();
}

macro_rules! probe {
    ($codec:ident, $args:ident) => {{
        use $codec as codec;
        if $args[1] == "write" {
            fixtures(&$args, |image| {
                codec::encode_planar(image, codec::EncodeMode::Lossless).unwrap()
            });
            return;
        }
        let data = fs::read("image.heif").unwrap();
        let index = ImageIndex::parse(&data).unwrap();
        if $args[1] == "read" {
            describe(&index, index.primary_id());
        } else {
            assert_eq!($args[1], "nested");
        }
        let alpha = index.alpha_image_id(index.primary_id()).unwrap();
        if let Some(id) = alpha.filter(|_| $args[1] == "read") {
            describe(&index, id);
        }
        let decode = |threads| {
            if alpha.is_some() {
                let image = codec::decode_planar_with_alpha_and_threads(&data, threads).unwrap();
                (
                    image.color,
                    image.alpha,
                    image.alpha_bit_depth,
                    image.premultiplied,
                )
            } else {
                (
                    codec::decode_planar_with_threads(&data, threads).unwrap(),
                    vec![],
                    0,
                    false,
                )
            }
        };
        let (color, mask, bits, prem) = decode(1);
        let (other, mask4, bits4, prem4) = decode(4);
        assert_eq!((bits, prem), (bits4, prem4));
        assert_eq!(
            (color.width, color.height, color.format),
            (other.width, other.height, other.format)
        );
        assert!(color.bytes == other.bytes && mask == mask4);
        if alpha.is_some() {
            println!("{} {}", bits, u8::from(prem));
        }
        planes::dump("planes", &color, &mask);
        let depth = color.format.bit_depth();
        let packed = |threads| {
            if alpha.is_some() && depth > 8 {
                let (img, flag) = codec::decode_wide_rgba_with_threads_and_precision(
                    &data,
                    WideFormat::RgbaLe,
                    threads,
                    AlphaPrecision::Libheif,
                )
                .unwrap();
                assert_eq!((img.bit_depth, flag), (depth, prem));
                (img.width, img.height, img.bytes)
            } else if alpha.is_some() {
                let img = codec::decode_rgba_with_threads_and_precision(
                    &data,
                    threads,
                    AlphaPrecision::Libheif,
                )
                .unwrap();
                assert_eq!(img.premultiplied, prem);
                (img.width, img.height, img.rgba)
            } else if depth > 8 {
                let img =
                    codec::decode_wide_with_threads(&data, WideFormat::RgbLe, threads).unwrap();
                assert_eq!(img.bit_depth, depth);
                (img.width, img.height, img.bytes)
            } else {
                let img = codec::decode_with_threads(&data, threads).unwrap();
                (img.width, img.height, img.rgb)
            }
        };
        let result = packed(1);
        assert_eq!((result.0, result.1), (color.width, color.height));
        assert!(result == packed(4));
        fs::write("rgb.rust", result.2).unwrap();
        if alpha.is_none() && depth > 8 {
            let rgb8 = codec::decode(&data).unwrap().rgb;
            assert!(rgb8 == codec::decode_with_threads(&data, 4).unwrap().rgb);
            fs::write("rgb8.rust", rgb8).unwrap();
        }
    }};
}

fn main() {
    let args: Vec<_> = env::args().collect();
    match args[2].as_str() {
        "avif" => probe!(heif_avif, args),
        "heic" => probe!(heif_heic, args),
        _ => panic!("codec"),
    }
}
