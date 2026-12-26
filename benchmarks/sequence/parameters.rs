// SPDX-License-Identifier: LGPL-3.0-or-later
//! Public Rust API counterpart of parameters_reference.cc.
use heif_core::uncompressed::{Compression, Image, Layout, UnciEncodingOptions, UnciParameters};
use heif_core::{ItemError, PrimaryItem};
use std::io::{self, BufRead};

fn replay<T, E>(
    create: impl Fn() -> T,
    get: impl Fn(&T, &str) -> Result<String, E>,
    set: impl Fn(&mut T, &str, &str) -> Result<(), E>,
    unsupported: impl Fn(&E) -> bool,
    default: impl Fn(&T, &str) -> bool,
) {
    let mut encoder = create();
    for line in io::stdin().lock().lines() {
        let line = line.unwrap();
        let mut fields = line.splitn(3, '\t');
        let reset = fields.next().unwrap() == "1";
        let name = fields.next().unwrap();
        let value = fields.next().unwrap();
        if reset {
            encoder = create();
        }
        let read = |e: &T| match get(e, name) {
            Ok(s) => s,
            Err(err) if unsupported(&err) => "!unsupported".to_owned(),
            Err(_) => "!invalid".to_owned(),
        };
        let before = read(&encoder);
        let has_default = default(&encoder, name);
        let status = match set(&mut encoder, name, value) {
            Ok(()) => "ok",
            Err(err) if unsupported(&err) => "unsupported",
            Err(_) => "invalid",
        };
        println!(
            "{}\t{before}\t{status}\t{}",
            u8::from(has_default),
            read(&encoder)
        );
    }
}

fn versions() {
    let show = |p: UnciParameters| {
        let method = match p.compression {
            None => 0,
            Some(Compression::Deflate) => 3,
            Some(Compression::Zlib) => 4,
            Some(Compression::Brotli) => 5,
        };
        println!(
            "{}\t{}\t{}\t{}\t{}\t{method}",
            p.version, p.image_width, p.image_height, p.tile_width, p.tile_height
        );
    };
    show(UnciParameters::default());
    for src in 0..=2 {
        for dst in 0..=2 {
            let a = UnciParameters {
                version: src,
                image_width: 96,
                image_height: 48,
                tile_width: 32,
                tile_height: 24,
                compression: Some(Compression::Zlib),
            };
            let mut b = UnciParameters {
                version: dst,
                image_width: 4,
                image_height: 4,
                tile_width: 2,
                tile_height: 2,
                compression: Some(Compression::Deflate),
            };
            b.copy_from_versioned(&a);
            show(b);
        }
    }
    let show = |o: UnciEncodingOptions| {
        println!(
            "{}\t{}\t{}",
            o.version,
            u8::from(o.prefer_short_form),
            u8::from(o.unci_parameters.is_some())
        );
    };
    show(UnciEncodingOptions::default());
    for src in 6..=9 {
        for dst in 6..=9 {
            let a = UnciEncodingOptions {
                version: src,
                prefer_short_form: false,
                unci_parameters: Some(UnciParameters::default()),
            };
            let mut b = UnciEncodingOptions {
                version: dst,
                ..Default::default()
            };
            b.copy_from_versioned(&a);
            show(b);
        }
    }
}

fn items() {
    let mut image = Layout::rgb(8, false).blank(16, 8).unwrap();
    for (i, plane) in image.planes.iter_mut().enumerate() {
        for (k, byte) in plane.iter_mut().enumerate() {
            *byte = ((k / 16) * 51 + (k % 16 * 3 + i) * 19) as u8;
        }
    }
    for line in io::stdin().lock().lines() {
        let line = line.unwrap();
        let fields = line.split_ascii_whitespace().collect::<Vec<_>>();
        let name = fields[0];
        let mode: u8 = fields[1].parse().unwrap();
        let compression = match fields[4] {
            "0" => None,
            "3" => Some(Compression::Deflate),
            "4" => Some(Compression::Zlib),
            "5" => Some(Compression::Brotli),
            _ => panic!(),
        };
        let direct = UnciParameters {
            image_width: 32,
            image_height: 16,
            tile_width: 16,
            tile_height: 8,
            compression,
            ..Default::default()
        };
        let nested = match mode {
            2 => Some(UnciParameters {
                image_width: 48,
                image_height: 8,
                compression: None,
                ..direct
            }),
            3 => None,
            4 => Some(UnciParameters {
                image_width: 31,
                ..direct
            }),
            _ => Some(direct),
        };
        let mut options = if mode == 5 {
            UnciEncodingOptions::default()
        } else {
            UnciEncodingOptions {
                version: fields[2].parse().unwrap(),
                prefer_short_form: fields[3] == "1",
                unci_parameters: nested,
            }
        };
        assert!(matches!(
            options.set_parameter("interleave", "planar"),
            Err(ItemError::Unsupported(_))
        ));
        let result = if mode == 0 {
            options.encode(&image)
        } else {
            let arg = matches!(mode, 2 | 5).then_some(direct);
            options.add_empty(arg, &image).and_then(|mut encoder| {
                for y in 0..2 {
                    for x in 0..2 {
                        encoder.set_tile(x, y, &image)?;
                    }
                }
                encoder.finish()
            })
        };
        let bytes = match result {
            Ok(file) => file,
            Err(ItemError::Missing(_) | ItemError::Invalid(_)) => {
                println!("{name}\tinvalid");
                continue;
            }
            Err(e) => panic!("{name}: {e}"),
        };
        let upstream = std::fs::read(format!("{name}.heif")).unwrap();
        let a = PrimaryItem::parse(&upstream).unwrap();
        let b = PrimaryItem::parse(&bytes).unwrap();
        assert_eq!(a.unc_c.unwrap()[0], b.unc_c.unwrap()[0], "{name} profile");
        assert_eq!(
            a.uncompressed_layout().unwrap().interleave,
            b.uncompressed_layout().unwrap().interleave,
            "{name} interleave"
        );
        assert_eq!(
            a.cmp_c.map(|s| &s[4..8]),
            b.cmp_c.map(|s| &s[4..8]),
            "{name} compression"
        );
        assert_eq!(
            a.uncompressed_tiling().unwrap(),
            b.uncompressed_tiling().unwrap(),
            "{name} tiling"
        );
        let ours = Image::decode(&bytes).unwrap();
        let theirs = Image::decode(&upstream).unwrap();
        assert_eq!(ours.planes, theirs.planes, "{name} pixels");
        std::fs::write(format!("{name}.rust.heif"), bytes).unwrap();
        println!("{name}\tok");
    }
}

/// Compare the reversible OpenJPEG codestream and recover the encoder input
/// planes on both sides. The caller independently decodes our file with libheif.
#[cfg(feature = "j2k")]
fn chroma(args: impl Iterator<Item = String>) {
    use heif_j2k::{Format::*, J2kParameters, PlanarImage, decode_planar};
    use std::fs;
    let [width, height, src, depth, matrix, full, preferred]: [u32; 7] = args
        .map(|s| s.parse().unwrap())
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    let format = [[I420, I420p10, I420p12], [I422, I422p10, I422p12]][(src - 1) as usize]
        [((depth - 8) / 2) as usize];
    let image = PlanarImage {
        width,
        height,
        format,
        bytes: fs::read("raw").unwrap(),
        source_color: heif_core::Nclx {
            matrix: matrix.try_into().unwrap(),
            full_range: full != 0,
            ..heif_pixels::ENCODE_COLOR
        },
    };
    let mut p = J2kParameters::openjpeg();
    p.set("chroma", if src == 1 { "422" } else { "420" })
        .unwrap();
    p.set_only_use_preferred_chroma_algorithm(preferred != 0);
    let rust = p.encode_planar(&image).unwrap();
    let upstream = fs::read("ref.heif").unwrap();
    let a = PrimaryItem::parse(&upstream).unwrap();
    let b = PrimaryItem::parse(&rust).unwrap();
    let reference = decode_planar(&upstream).unwrap();
    let result = decode_planar(&rust).unwrap();
    assert_eq!(
        (reference.format, reference.width, reference.height),
        (result.format, width, height)
    );
    assert_eq!(u32::from(result.format.chroma_id()), 3 - src);
    assert_eq!(u32::from(result.format.bit_depth()), depth);
    let y_bytes = width as usize * height as usize * format.bytes_per_sample();
    println!(
        "{} {} {} {} {} {}",
        a.data.len(),
        b.data.len(),
        a.data == b.data,
        reference.bytes == result.bytes,
        image.bytes[..y_bytes] == reference.bytes[..y_bytes],
        image.bytes[..y_bytes] == result.bytes[..y_bytes]
    );
    fs::write("rust.heif", rust).unwrap();
    fs::write("rust.yuv", result.bytes).unwrap();
    fs::write("ref.yuv", reference.bytes).unwrap();
}

fn main() {
    let mut args = std::env::args().skip(1);
    let id = args.next().unwrap();
    match args.next().unwrap().as_str() {
        #[cfg(feature = "j2k")]
        "chroma" => return chroma(args),
        "unci" => return versions(),
        "items" => return items(),
        "replay" => {}
        _ => panic!(),
    }
    match id.as_str() {
        "uncompressed" => {
            let options = UnciEncodingOptions::default();
            for (name, _) in UnciEncodingOptions::STRING_PARAMETERS {
                assert_eq!(options.valid_string_values(name).unwrap(), None);
            }
            assert!(matches!(
                options.valid_string_values("unknown-p11"),
                Err(ItemError::Unsupported(_))
            ));
            replay(
                UnciEncodingOptions::default,
                UnciEncodingOptions::get_parameter,
                UnciEncodingOptions::set_parameter,
                |e| matches!(e, ItemError::Unsupported(_)),
                UnciEncodingOptions::has_default,
            );
        }
        "rav1e" | "svt" => {
            use heif_avif::{Av1EncoderParameters as P, Av1ParameterError, EncoderBackend};
            let backend = if id == "svt" {
                EncoderBackend::Svt
            } else {
                EncoderBackend::Rav1e
            };
            replay(
                || P::new(backend).unwrap(),
                P::get,
                P::set,
                |e| matches!(e, Av1ParameterError::Unsupported),
                P::has_default,
            );
        }
        "kvazaar" => {
            use heif_heic::KvazaarParameters as P;
            replay(
                P::default,
                P::get,
                P::set,
                |e| matches!(e, ItemError::Unsupported(_)),
                |_, n| matches!(n, "quality" | "lossless"),
            );
        }
        #[cfg(feature = "jpeg")]
        "jpeg" => {
            use heif_jpeg::JpegParameters as P;
            replay(
                P::default,
                P::get,
                P::set,
                |e| matches!(e, ItemError::Unsupported(_)),
                |_, n| n == "quality",
            );
        }
        #[cfg(feature = "j2k")]
        "openjpeg" | "openjph" | "openjph-extended" => {
            use heif_j2k::J2kParameters as P;
            replay(
                || match id.as_str() {
                    "openjpeg" => P::openjpeg(),
                    "openjph-extended" => P::openjph_with_tile_parts(),
                    _ => P::openjph(),
                },
                P::get,
                P::set,
                |e| matches!(e, heif_j2k::Error::Container(ItemError::Unsupported(_))),
                P::has_default,
            );
        }
        #[cfg(feature = "avc")]
        "x264" => {
            use heif_avc::X264Parameters as P;
            replay(
                P::default,
                P::get,
                P::set,
                |e| matches!(e, heif_avc::Error::Unsupported(_)),
                P::has_default,
            );
        }
        #[cfg(feature = "vvc")]
        "vvenc" | "uvg266" => {
            use heif_vvc::{EncoderBackend, EncoderOptions as P};
            let backend = if id == "vvenc" {
                EncoderBackend::Vvenc
            } else {
                EncoderBackend::Uvg266
            };
            replay(
                || P {
                    backend,
                    ..Default::default()
                },
                P::get,
                P::set,
                |e| matches!(e, heif_vvc::Error::Unsupported(_)),
                |_, n| matches!(n, "quality" | "lossless"),
            );
        }
        _ => panic!("unsupported encoder {id}"),
    }
}
