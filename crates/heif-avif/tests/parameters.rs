// SPDX-License-Identifier: LGPL-3.0-or-later
#![cfg(feature = "encode")]

use heif_avif::{
    Av1EncoderParameters as Params,
    Av1ParameterError::{Invalid, Unsupported},
    EncodeError,
    EncoderBackend::{self, Rav1e, Svt},
    Format, PlanarImage, SequenceDecoder, SequenceEncoder, decode_planar,
};
use heif_core::PrimaryItem;
use heif_pixels::ENCODE_COLOR;

fn enabled() -> impl Iterator<Item = EncoderBackend> {
    [Rav1e, Svt].into_iter().filter(|b| b.available())
}

fn pattern() -> PlanarImage {
    let bytes = (0..(256 * 128 * 3 / 2))
        .map(|k| (k * 37 + (k >> 8) * 61 + (k % 73) * 9) as u8)
        .collect();
    PlanarImage {
        width: 256,
        height: 128,
        bytes,
        format: Format::I420,
        source_color: ENCODE_COLOR,
    }
}

#[test]
fn parameter_inventory_and_domains() {
    assert!(Params::new(EncoderBackend::Aom).is_err());
    for b in [Rav1e, Svt] {
        if !b.available() {
            assert_eq!(Params::new(b), Err(EncodeError::BackendUnavailable(b)));
            continue;
        }
        let mut p = Params::new(b).unwrap();
        for &name in p.names() {
            assert_eq!(p.has_default(name), name != "qp");
            assert_eq!(p.get(name).is_ok(), p.has_default(name));
        }
        for name in ["tile-rows", "tile-cols"] {
            assert_eq!(p.get(name).unwrap(), "4");
            for count in [1, 2, 4, 8, 16, 32, 64] {
                p.set(name, &count.to_string()).unwrap();
                assert_eq!(p.get(name).unwrap(), count.to_string());
            }
            for bad in ["0", "3", "5", "65", "-1", "none", "128"] {
                let old = p;
                assert_eq!(p.set(name, bad), Err(Invalid));
                assert_eq!(p, old);
            }
        }
        assert_eq!(p.get("threads").unwrap(), "4");
        p.set("threads", "  +16x").unwrap();
        assert_eq!(p.get("threads").unwrap(), "16");
        assert_eq!(p.set("threads", "17"), Err(Invalid));
        assert_eq!(
            p.set("speed", if b == Rav1e { "11" } else { "14" }),
            Err(Invalid)
        );
        assert_eq!(p.get("speed").unwrap(), if b == Rav1e { "8" } else { "12" });
        assert_eq!(p.set("unknown", "3"), Err(Unsupported));
        assert_eq!(p.get("unknown"), Err(Unsupported));
        assert_eq!(p.set_quality(-1), Err(Invalid));
        assert_eq!(p.set_quality(101), Err(Invalid));
        assert_eq!(p.quality(), if b == Rav1e { 0 } else { 50 });
    }
}

#[test]
fn named_and_dedicated_accessors_are_distinct() {
    if let Ok(mut p) = Params::new(Rav1e) {
        assert_eq!(p.set("quality", "80"), Err(Unsupported));
        assert_eq!(p.get("quality"), Err(Unsupported));
        p.set_quality(80).unwrap();
        assert_eq!(p.quality(), 80);
        assert_eq!(p.set("lossless", "true"), Err(Unsupported));
        assert!(!p.supports_lossless());
        assert!(p.lossless());
        p.set("min-q", "255").unwrap();
        assert!(!p.lossless());
        assert_eq!(p.set("min-q", "256"), Err(Invalid));
        p.set_lossless(true);
        p.set_lossless(false);
        assert!(p.lossless());
        assert_eq!(p.get("min-q").unwrap(), "0");
        assert_eq!(p.set("chroma", "400"), Err(Invalid));
        assert_eq!(p.get("chroma").unwrap(), "420");
    }
    if let Ok(mut p) = Params::new(Svt) {
        assert_eq!(p.set("chroma", "420"), Err(Unsupported));
        assert_eq!(p.get("chroma"), Err(Unsupported));
        assert_eq!(p.get("qp"), Err(Unsupported));
        for name in ["min-q", "max-q", "qp"] {
            for value in ["0", "63"] {
                p.set(name, value).unwrap();
                assert_eq!(p.get(name).unwrap(), value);
            }
            for bad in ["-1", "64", "99999999999999"] {
                assert_eq!(p.set(name, bad), Err(Invalid));
                assert_eq!(p.get(name).unwrap(), "63");
            }
        }
        p.set("quality", "75").unwrap();
        assert_eq!(p.get("qp").unwrap(), "63");
        assert_eq!(p.get("tune").unwrap(), "psnr");
        for &tune in p.choices("tune").unwrap() {
            p.set("tune", tune).unwrap();
            assert_eq!(p.get("tune").unwrap(), tune);
        }
        assert_eq!(p.set("tune", "invalid"), Err(Unsupported));
        if p.supports_lossless() {
            p.set("lossless", "true").unwrap();
            assert!(p.lossless());
            p.set("lossless", "yes").unwrap();
            assert!(!p.lossless());
            assert_eq!(p.get("qp").unwrap(), "63");
        } else {
            assert_eq!(p.set("lossless", "1"), Err(Unsupported));
            p.set_lossless(true);
            p.set_lossless(false);
            assert!(p.lossless());
            assert_eq!(p.quality(), 100);
            for name in ["min-q", "max-q", "qp"] {
                assert_eq!(p.get(name).unwrap(), "0");
            }
        }
    }
}

#[cfg(feature = "rav1e")]
#[test]
fn rav1e_422_obeys_encoder_chroma_policy() {
    let source = pattern();
    let mut params = Params::new(Rav1e).unwrap();
    params.set_quality(73).unwrap();
    params.set("chroma", "422").unwrap();
    assert!(!params.only_use_preferred_chroma_algorithm());
    // A profile can request a matching subsampling, but not a depth change.
    let mut seq =
        SequenceEncoder::with_profile(Default::default(), heif_avif::VisualHandler::Picture, None)
            .unwrap();
    seq.set_picture_parameters(params).unwrap();
    seq.set_output_format(Format::I422p10).unwrap();
    assert!(matches!(
        seq.push_frame(&source, None, 40),
        Err(EncodeError::Invalid(_))
    ));
    let default = params.encode_planar(&source).unwrap();
    params.set_only_use_preferred_chroma_algorithm(true);
    let preferred = params.encode_planar(&source).unwrap();
    assert!(default != preferred);
    for (only, encoded) in [(false, default), (true, preferred)] {
        let planes = source.convert_encoder_chroma(2, only).unwrap().unwrap();
        assert!(params.encode_planar(&planes).unwrap() == encoded);
    }
}

#[test]
fn still_and_picture_track_use_the_selected_parameters() {
    let source = pattern();
    for backend in enabled() {
        let mut p = Params::new(backend).unwrap();
        p.set_quality(72).unwrap();
        p.set("threads", "1").unwrap();
        p.set("tile-rows", "1").unwrap();
        p.set("tile-cols", "2").unwrap();
        let target = if backend == Rav1e {
            p.set("chroma", "444").unwrap();
            Format::I444
        } else {
            p.set("qp", "21").unwrap();
            let file = p.encode_planar(&source).unwrap();
            p.set_quality(1).unwrap();
            assert!(file == p.encode_planar(&source).unwrap());
            Format::I420
        };
        let first = p.encode_planar(&source).unwrap();
        assert_eq!(decode_planar(&first).unwrap().format, target);
        let mut seq = SequenceEncoder::new(Default::default()).unwrap();
        seq.set_picture_parameters(p).unwrap();
        seq.push_frame(&source, None, 40).unwrap();
        assert!(seq.set_picture_parameters(p).is_err());
        seq.push_frame(&source, None, 75).unwrap();
        let bytes = seq.finish().unwrap();
        let mut frames = SequenceDecoder::new(&bytes).unwrap();
        for pts in [0, 40] {
            let frame = frames.next().unwrap().unwrap();
            assert_eq!((frame.pts, frame.image.format), (pts, target));
        }
        assert!(frames.next().is_none());
    }
}

#[test]
#[ignore = "requires benchmarks/sequence/test-av1-parameters.sh"]
fn upstream_av1_parameter_encodes() {
    let executable = std::env::var_os("AV1_PARAMETERS_REFERENCE").unwrap();
    let source = pattern();
    let mut checked = 0;
    for backend in enabled() {
        let default = Params::new(backend).unwrap();
        let cases = |args: &[(&str, &str)]| {
            let mut params = default;
            let mut cmd = std::process::Command::new(&executable);
            cmd.arg(if backend == Rav1e { "rav1e" } else { "svt" });
            for &(name, value) in args {
                cmd.args([name, value]);
                match name {
                    "@quality" => params.set_quality(value.parse().unwrap()).unwrap(),
                    "@lossless" => params.set_lossless(value == "1"),
                    "@strict" => params.set_only_use_preferred_chroma_algorithm(value == "1"),
                    _ => params.set(name, value).unwrap(),
                }
            }
            let reference = cmd.output().unwrap();
            assert!(
                reference.status.success(),
                "{backend:?} {args:?}: {}",
                String::from_utf8_lossy(&reference.stderr)
            );
            let file = params.encode_planar(&source).unwrap();
            let left = PrimaryItem::parse(&reference.stdout).unwrap();
            let right = PrimaryItem::parse(&file).unwrap();
            let original = decode_planar(&reference.stdout).unwrap();
            let rust = decode_planar(&file).unwrap();
            println!(
                "AV1 parameters {backend:?} {args:?} bytes={}/{} packet={} pixels={} source={}",
                left.data.len(),
                right.data.len(),
                left.data == right.data,
                original.bytes == rust.bytes,
                rust.bytes == source.bytes
            );
            assert_eq!(
                (original.width, original.height, original.format),
                (rust.width, rust.height, rust.format)
            );
            assert!(left.data == right.data && original.bytes == rust.bytes);
            if args.contains(&("@lossless", "1")) {
                assert_eq!(rust.bytes == source.bytes, params.supports_lossless());
            }
        };
        for args in [
            &[][..],
            &[
                ("@quality", "73"),
                ("threads", "1"),
                ("tile-rows", "1"),
                ("tile-cols", "2"),
            ],
            &[
                ("@quality", "68"),
                ("speed", "9"),
                ("min-q", "9"),
                ("tile-rows", "2"),
                ("tile-cols", "1"),
            ],
            &[("@lossless", "1")],
        ] {
            cases(args);
            checked += 1;
        }
        if backend == Rav1e {
            for chroma in ["422", "444"] {
                cases(&[("@quality", "73"), ("chroma", chroma)]);
                checked += 1;
            }
            cases(&[("@quality", "73"), ("chroma", "422"), ("@strict", "1")]);
            checked += 1;
        } else {
            for &tune in default.choices("tune").unwrap() {
                cases(&[
                    ("qp", "19"),
                    ("quality", "10"),
                    ("min-q", "4"),
                    ("max-q", "52"),
                    ("tune", tune),
                ]);
                checked += 1;
            }
        }
    }
    assert!(checked > 0);
}
