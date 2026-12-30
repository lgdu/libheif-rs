// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_vvc::{EncoderBackend, EncoderOptions, Error, LosslessEffect};

#[test]
fn parameter_conversions_and_independent_lossless_state() {
    for backend in [EncoderBackend::Uvg266, EncoderBackend::Vvenc] {
        let mut options = EncoderOptions {
            backend,
            ..Default::default()
        };
        assert_eq!(options.get("quality").unwrap(), "50");
        assert_eq!(options.get("lossless").unwrap(), "0");
        assert_eq!(
            options.libheif_lossless_effect(),
            LosslessEffect::NotRequested
        );
        options.set_lossless(true).unwrap();
        assert_eq!(
            options.libheif_lossless_effect(),
            match backend {
                EncoderBackend::Uvg266 => LosslessEffect::ForwardedToUvg266,
                EncoderBackend::Vvenc => LosslessEffect::IgnoredByVvenc,
            }
        );
        for (value, expected) in [("0", 0), ("100", 100), ("bad", 0), ("  +063qp", 63)] {
            options.set("quality", value).unwrap();
            assert_eq!(options.quality, expected);
            assert_eq!(options.get("lossless").unwrap(), "1");
        }
        for value in ["-1", "101", "4294967297"] {
            assert!(matches!(
                options.set("quality", value),
                Err(Error::Invalid(_))
            ));
            assert_eq!(options.quality, 63);
        }
        options.set_quality(70).unwrap();
        for input in ["true", "false", "1", "2", "0", "TRUE", " 1", "on"] {
            options.set("lossless", input).unwrap();
            assert_eq!(options.lossless, input == "true" || input == "1");
            assert_eq!(options.get("quality").unwrap(), "70");
        }
        assert!(matches!(
            options.set("Quality", "9"),
            Err(Error::Unsupported(_))
        ));
        assert!(matches!(options.get("unknown"), Err(Error::Unsupported(_))));
        assert_eq!(options.quality, 70);
    }
}

#[cfg(any(feature = "uvg266", feature = "vvenc"))]
mod native {
    use super::*;
    use heif_core::PrimaryItem;
    use heif_pixels::ENCODE_COLOR;
    use heif_vvc::{
        Format, PlanarImage, SequenceEncoder, SequencePlays, VvcTrack, encode_planar,
        encode_planar_with_libheif_parameters,
    };

    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    // The 8-bit 4:2:0 input used by benchmarks/sequence/vvc.py.
    fn fixture(frame: usize) -> PlanarImage {
        let mut bytes = Vec::new();
        for (plane, side) in [128, 64, 64].into_iter().enumerate() {
            for y in 0..side {
                for x in 0..side {
                    bytes.push(
                        (x * 17 + y * 11 + plane * 191 + frame * 73 + (x * y % 29) * 3) as u8,
                    );
                }
            }
        }
        PlanarImage {
            width: 128,
            height: 128,
            format: Format::I420,
            bytes,
            source_color: ENCODE_COLOR,
        }
    }

    #[test]
    fn unverified_lossless_output_requires_opt_in_for_stills_and_tracks() {
        let _guard = LOCK.lock().unwrap();
        let image = fixture(0);
        for backend in [EncoderBackend::Vvenc, EncoderBackend::Uvg266] {
            let mut options = EncoderOptions {
                backend,
                ..Default::default()
            };
            options.set("lossless", "true").unwrap();
            let plays = SequencePlays::Finite(1);
            if !backend.available() {
                assert!(
                    matches!(encode_planar_with_libheif_parameters(&image, options), Err(Error::EncoderUnavailable(b)) if b == backend)
                );
                continue;
            }
            assert!(matches!(
                encode_planar(&image, options),
                Err(Error::Unsupported(_))
            ));
            assert!(matches!(
                SequenceEncoder::new(128, 128, 1000, plays, ENCODE_COLOR, options),
                Err(Error::Unsupported(_))
            ));
            let (compat, effect) = encode_planar_with_libheif_parameters(&image, options).unwrap();
            assert_eq!(effect, options.libheif_lossless_effect());
            let (mut seq, effect) = SequenceEncoder::new_with_libheif_parameters(
                128,
                128,
                1000,
                plays,
                ENCODE_COLOR,
                options,
            )
            .unwrap();
            assert_eq!(effect, options.libheif_lossless_effect());
            seq.push_frame(&image, 100).unwrap();
            seq.push_frame(&fixture(1), 125).unwrap();
            let movie = seq.finish().unwrap();
            let track = VvcTrack::parse(&movie).unwrap();
            assert_eq!(track.samples().len(), 2);
            options.set_lossless(false).unwrap();
            let regular = encode_planar(&image, options).unwrap();
            let packets_match = PrimaryItem::parse(&regular).unwrap().data
                == PrimaryItem::parse(&compat).unwrap().data;
            assert_eq!(packets_match, backend == EncoderBackend::Vvenc);
        }
    }

    #[cfg(all(
        feature = "vvenc",
        feature = "uvg266",
        feature = "vvdec",
        feature = "ffmpeg"
    ))]
    #[test]
    #[ignore = "requires VVC_REFERENCE from benchmarks/sequence/build-vvc.sh"]
    fn upstream_p1111_vvc_parameters() {
        use heif_vvc::{DecoderBackend, decode_planar_with_backend};
        use std::{
            env, fs,
            process::{self, Command},
        };

        let _guard = LOCK.lock().unwrap();
        let reference =
            fs::canonicalize(env::var_os("VVC_REFERENCE").expect("VVC_REFERENCE")).unwrap();
        let version = heif_vvc::decoder_info(DecoderBackend::Vvdec)
            .unwrap()
            .version;
        if let Ok(expected) = env::var("VVC_EXPECT_VERSION") {
            assert_eq!(version, expected, "check the VVdeC runtime search path");
        }
        let scalar = if (cfg!(target_arch = "aarch64")
            || env::var_os("VVC_PLANE_COMPARISON").is_some())
            && matches!(version, "3.3.0" | "3.4.0-dev")
        {
            Some(
                fs::canonicalize(
                    env::var_os("VVC_SCALAR_REFERENCE")
                        .expect("VVdeC on ARM64 requires a scalar control"),
                )
                .unwrap(),
            )
        } else {
            None
        };
        let mut planes = String::from(
            "encoder,quality,plane,bytes,different,first_x,first_y,max_delta,scalar,ffmpeg\n",
        );
        let mut comparison =
            String::from("encoder,quality,bytes,different_from_default,max_delta,scalar,ffmpeg\n");
        let work = env::temp_dir().join(format!("vvc-parameters-{}", process::id()));
        fs::create_dir(&work).unwrap();
        let invoke = |args: &[&str]| {
            Command::new(&reference)
                .current_dir(&work)
                .args(args)
                .output()
                .unwrap()
        };
        let image = fixture(0);
        for (backend, name) in [
            (EncoderBackend::Vvenc, "vvenc"),
            (EncoderBackend::Uvg266, "uvg266"),
        ] {
            fs::write(work.join("raw"), &image.bytes).unwrap();
            for value in ["default", "0", "70", "100", "lossless"] {
                let mut options = EncoderOptions {
                    backend,
                    ..Default::default()
                };
                match value {
                    "default" => (),
                    "lossless" => options.set("lossless", "true").unwrap(),
                    _ => options.set("quality", value).unwrap(),
                }
                let output = invoke(&[
                    "encode", "still", name, "128", "128", "1", "8", value, "ref",
                ]);
                assert!(
                    output.status.success(),
                    "{name} {value}: {}",
                    String::from_utf8_lossy(&output.stderr)
                );
                let original = fs::read(work.join("ref")).unwrap();
                let (rust, effect) =
                    encode_planar_with_libheif_parameters(&image, options).unwrap();
                fs::write(work.join("rust"), &rust).unwrap();
                let item = PrimaryItem::parse(&rust).unwrap();
                assert!(
                    item.data == PrimaryItem::parse(&original).unwrap().data,
                    "{name} {value} media"
                );
                for (id, decoder) in [
                    ("vvdec", DecoderBackend::Vvdec),
                    ("ffmpeg", DecoderBackend::Ffmpeg),
                ] {
                    let output = invoke(&["decode", "still", id, "rust", "raw-decoded"]);
                    let raw = fs::read(work.join("raw-decoded")).unwrap();
                    let decoded = decode_planar_with_backend(&original, decoder);
                    if effect == LosslessEffect::ForwardedToUvg266 {
                        // Pinned uvg266 0.8.1 emits an undecodable bitstream.
                        assert_eq!(output.status.code(), Some(1));
                        assert!(
                            String::from_utf8_lossy(&output.stderr)
                                .contains("7/0 Decoder plugin generated an error")
                        );
                        assert!(raw.is_empty());
                        assert!(matches!(decoded,Err(Error::Decode(d)) if d==decoder));
                        eprintln!("{name} {value} {id} {} bytes rejected", item.data.len());
                        continue;
                    }
                    assert!(output.status.success());
                    assert_eq!(
                        &raw[..20],
                        [128u32, 128, 1, 8, 0].map(u32::to_le_bytes).as_flattened()
                    );
                    let pixels = decoded.unwrap();
                    assert_eq!(
                        (pixels.width, pixels.height, pixels.format),
                        (128, 128, Format::I420)
                    );
                    if let Some(control) = scalar.as_ref().filter(|_| id == "vvdec") {
                        // On ARM64, compare against both libheif dispatches.
                        // Require two independent exact pixel matches. Report
                        // stock SIMD discrepancies instead of masking them.
                        let args = ["decode", "still", "vvdec", "rust", "scalar"];
                        assert!(
                            Command::new(control)
                                .current_dir(&work)
                                .args(args)
                                .status()
                                .unwrap()
                                .success()
                        );
                        let ff = invoke(&["decode", "still", "ffmpeg", "rust", "ffmpeg"]);
                        assert!(ff.status.success());
                        for path in ["scalar", "ffmpeg"] {
                            let data = fs::read(work.join(path)).unwrap();
                            assert_eq!(&data[..20], &raw[..20]);
                            assert!(pixels.bytes == data[20..], "{name} {value} {path}");
                        }
                        assert_eq!(pixels.bytes.len(), raw.len() - 20);
                        // Export only synthetic inputs. The optional standalone
                        // decoder audit must run on these very same NAL units.
                        if let Some(dir) = env::var_os("VVC_VECTOR_DIR") {
                            let dir = std::path::Path::new(&dir);
                            let stem = dir.join(format!("{name}-{value}"));
                            let entry =
                                heif_vvc::VvcEntry::parse(item.vvc_config.unwrap()).unwrap();
                            let packet = entry.annex_b(&item.data, true).unwrap();
                            fs::write(stem.with_extension("266"), packet).unwrap();
                            fs::write(stem.with_extension("heif"), &rust).unwrap();
                            fs::write(stem.with_extension("yuv"), &pixels.bytes).unwrap();
                        }
                        let mut start = 0;
                        for (name_plane, width) in [("Y", 128), ("Cb", 64), ("Cr", 64)] {
                            let end = start + width * width;
                            let diffs = pixels.bytes[start..end]
                                .iter()
                                .zip(&raw[20 + start..20 + end])
                                .map(|(a, b)| a.abs_diff(*b));
                            let changed = diffs.clone().filter(|&d| d != 0).count();
                            let first = diffs
                                .clone()
                                .position(|d| d != 0)
                                .map(|i| format!("{},{}", i % width, i / width))
                                .unwrap_or_else(|| ",".into());
                            let peak = diffs.max().unwrap();
                            planes.push_str(&format!("{name},{value},{name_plane},{},{changed},{first},{peak},exact,exact\n",end-start));
                            start = end;
                        }
                        assert_eq!(start, pixels.bytes.len());
                        let diffs = pixels
                            .bytes
                            .iter()
                            .zip(&raw[20..])
                            .map(|(a, b)| a.abs_diff(*b));
                        let count = diffs.clone().filter(|&d| d != 0).count();
                        let max = diffs.max().unwrap();
                        comparison.push_str(&format!(
                            "{name},{value},{},{count},{max},exact,exact\n",
                            pixels.bytes.len()
                        ));
                    } else {
                        assert!(pixels.bytes == raw[20..], "{name} {value} {id}");
                    }
                    let delta = pixels
                        .bytes
                        .iter()
                        .zip(&image.bytes)
                        .map(|(a, b)| a.abs_diff(*b))
                        .max()
                        .unwrap();
                    if effect == LosslessEffect::IgnoredByVvenc {
                        assert!(delta > 0);
                    }
                    eprintln!(
                        "{name} {value} {id} {} bytes max_delta={delta}",
                        item.data.len()
                    );
                }
            }
        }
        if let Some(csv) = env::var_os("VVC_PLANE_COMPARISON") {
            assert_eq!(planes.lines().count(), 28);
            fs::write(csv, planes).unwrap();
        }
        if let Some(csv) = env::var_os("VVC_COMPARISON") {
            assert_eq!(comparison.lines().count(), 10); // uvg266 lossless is rejected
            fs::write(csv, comparison).unwrap();
        }
        fs::remove_dir_all(work).unwrap();
    }
}
