// SPDX-License-Identifier: LGPL-3.0-or-later
#![cfg(feature = "x264")]

use heif_avc::{AvcEntry, AvcTrack, Error, Format, PlanarImage, SequencePlays, X264Parameters};
use heif_core::PrimaryItem;
use heif_pixels::ENCODE_COLOR;

fn image() -> PlanarImage {
    PlanarImage {
        width: 96,
        height: 64,
        format: Format::I444,
        source_color: ENCODE_COLOR,
        bytes: (0..96 * 64 * 3)
            .map(|i| {
                let x = i % 96;
                let y = i / 96;
                (3 * x + y * 6 + (x % 19) * y) as u8
            })
            .collect(),
    }
}

fn sampled_image(source: &str) -> PlanarImage {
    let mut raw = image();
    raw.format = match source {
        "420" => Format::I420,
        "422" => Format::I422,
        "420p10" => Format::I420p10,
        "422p10" => Format::I422p10,
        _ => panic!("unexpected test format"),
    };
    let n = heif_pixels::PlanarInfo::required_bytes(raw.width, raw.height, raw.format).unwrap();
    raw.bytes.truncate(n / raw.format.bytes_per_sample());
    if raw.format.bit_depth() == 10 {
        raw.bytes = raw
            .bytes
            .into_iter()
            .enumerate()
            .flat_map(|(i, b)| (u16::from(b) * 4 + (i % 4) as u16).to_le_bytes())
            .collect();
    }
    raw
}

#[test]
fn both_encoder_chroma_paths() {
    for (source, target) in [
        ("420", "422"),
        ("422", "420"),
        ("420p10", "422"),
        ("422p10", "420"),
    ] {
        let raw = sampled_image(source);
        let mut p = X264Parameters::default();
        p.set("chroma", target).unwrap();
        p.set("x264:qp", "0").unwrap();
        assert!(!p.only_use_preferred_chroma_algorithm());
        let default = p.encode_planar(&raw).unwrap();
        p.set_only_use_preferred_chroma_algorithm(true);
        let preferred = p.encode_planar(&raw).unwrap();
        assert!(vcl(&default) != vcl(&preferred));
        #[cfg(feature = "ffmpeg")]
        {
            let y = (raw.width * raw.height) as usize * raw.format.bytes_per_sample();
            assert!(heif_avc::decode_planar(&preferred).unwrap().bytes[..y] == raw.bytes[..y]);
            assert!(heif_avc::decode_planar(&default).unwrap().bytes[..y] != raw.bytes[..y]);
        }
        p.reset();
        assert!(!p.only_use_preferred_chroma_algorithm());
    }
}

#[test]
fn descriptor_defaults_and_updates() {
    let mut p = X264Parameters::default();
    for (key, value) in X264Parameters::NAMES
        .into_iter()
        .zip(["50", "0", "slow", "ssim", "2", "0", "420"])
    {
        assert_eq!(p.get(key).unwrap(), value, "{key}");
        assert_eq!(p.has_default(key), key != "complexity");
    }
    for (name, lo, hi) in [
        ("quality", 0, 100),
        ("complexity", 0, 100),
        ("tu-intra-depth", 1, 4),
    ] {
        for i in lo..=hi {
            p.set(name, &i.to_string()).unwrap();
            assert_eq!(p.get(name).unwrap(), i.to_string());
        }
        for i in [lo - 1, hi + 1] {
            assert!(matches!(
                p.set(name, &i.to_string()),
                Err(Error::Invalid(_))
            ));
            assert_eq!(p.get(name).unwrap(), hi.to_string());
        }
    }
    for (name, value) in [
        ("preset", "Slow"),
        ("tune", "zerolatency"),
        ("chroma", "400"),
        ("tu-intra-depth", "bad"),
    ] {
        let before = p.get(name).unwrap();
        assert!(matches!(p.set(name, value), Err(Error::Invalid(_))));
        assert_eq!(p.get(name).unwrap(), before);
    }
    p.set("quality", "  +009px").unwrap();
    assert_eq!(p.get("quality").unwrap(), "9");
    p.set_quality(30).unwrap();
    assert_eq!(p.get("quality").unwrap(), "30");
    p.set_lossless(true).unwrap();
    assert_eq!(p.get("lossless").unwrap(), "1");
    p.set("lossless", "yes").unwrap();
    assert_eq!(p.get("lossless").unwrap(), "0");
    assert!(matches!(p.set("qp", "3"), Err(Error::Unsupported(_))));
    assert!(p.set("x264:key\0", "3").is_err());
    assert!(p.set("x264:qp", "3\0").is_err());
    p.set("x264:qp", "3").unwrap();
    assert!(!p.has_default("x264:qp"));
    assert!(matches!(p.get("x264:qp"), Err(Error::Unsupported(_))));
}

fn vcl(file: &[u8]) -> Vec<u8> {
    let item = PrimaryItem::parse(file).unwrap();
    packet_vcl(&item.data)
}

fn packet_vcl(mut data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while !data.is_empty() {
        let n = 4 + u32::from_be_bytes(data[..4].try_into().unwrap()) as usize;
        if matches!(data[4] & 31, 1..=5) {
            out.extend_from_slice(&data[..n]);
        }
        data = &data[n..];
    }
    assert!(!out.is_empty());
    out
}

#[test]
fn ordered_parameters_affect_the_encoder() {
    let image = image();
    let mut p = X264Parameters::default();
    p.set("chroma", "444").unwrap();
    let base = vcl(&p.encode_planar(&image).unwrap());
    for (name, value) in [
        ("tu-intra-depth", "4"),
        ("complexity", "59"),
        ("complexity", "60"),
        ("lossless", "true"),
    ] {
        p.set(name, value).unwrap();
        assert!(base == vcl(&p.encode_planar(&image).unwrap()), "{name}");
    }
    p.set("x264:crf", "35").unwrap();
    assert!(base != vcl(&p.encode_planar(&image).unwrap()));
    p.set_quality(50).unwrap();
    assert!(base == vcl(&p.encode_planar(&image).unwrap()));
    p.set("x264:crf", "35").unwrap();
    assert!(base != vcl(&p.encode_planar(&image).unwrap()));
    p.set("x264:qp", "0").unwrap();
    let coded = p.encode_planar(&image).unwrap();
    assert!(base != vcl(&coded));
    #[cfg(feature = "ffmpeg")]
    assert!(heif_avc::decode_planar(&coded).unwrap().bytes == image.bytes);
    for (name, value) in [
        ("x264:qp", "unknown"),
        ("x264:missing", "0"),
        ("x264:chroma", "422"),
    ] {
        let mut bad = X264Parameters::default();
        bad.set(name, value).unwrap();
        assert!(matches!(
            bad.encode_planar(&image),
            Err(Error::Unsupported(_))
        ));
    }
}

#[test]
fn requested_chroma_and_sequence_snapshot() {
    let image = image();
    let mut p = X264Parameters::default();
    for (name, id) in [("420", 1), ("422", 2), ("444", 3)] {
        p.set("chroma", name).unwrap();
        let data = p.encode_planar(&image).unwrap();
        let primary = PrimaryItem::parse(&data).unwrap();
        assert_eq!(
            AvcEntry::parse(primary.avc_config.unwrap())
                .unwrap()
                .chroma(),
            id
        );
    }
    p.set("x264:keyint", "1").unwrap();
    let mut encoder = p
        .sequence_encoder(96, 64, 1000, SequencePlays::Finite(1), ENCODE_COLOR)
        .unwrap();
    p.set("x264:unknown", "on").unwrap();
    for duration in [10, 20, 30] {
        encoder.push_frame(&image, duration).unwrap();
    }
    let data = encoder.finish().unwrap();
    let track = AvcTrack::parse(&data).unwrap();
    assert_eq!(track.samples().len(), 3);
    assert!(track.samples().iter().all(|s| s.is_sync));
}

#[test]
fn native_overwrite_reset_and_layout_guards() {
    let raw = image();
    let mut p = X264Parameters::default();
    let baseline = vcl(&p.encode_planar(&raw).unwrap());
    p.set("x264:qp", "invalid").unwrap();
    assert!(matches!(p.encode_planar(&raw), Err(Error::Unsupported(_))));
    p.set("x264:qp", "20").unwrap();
    let qp = vcl(&p.encode_planar(&raw).unwrap());
    assert!(qp != baseline);
    p.set_lossless(true).unwrap();
    assert!(vcl(&p.encode_planar(&raw).unwrap()) != qp);
    p.set_lossless(false).unwrap();
    assert!(vcl(&p.encode_planar(&raw).unwrap()) == qp);
    p.set("x264:unknown", "1").unwrap();
    p.set("chroma", "444").unwrap();
    p.set("complexity", "75").unwrap();
    p.set_quality(78).unwrap();
    p.reset();
    assert!(vcl(&p.encode_planar(&raw).unwrap()) == baseline);
    assert_eq!(p.get("complexity").unwrap(), "0");
    p.set("x264:crop-rect", "2,2,0,0").unwrap();
    assert!(matches!(p.encode_planar(&raw), Err(Error::Invalid(_))));
    p.set("x264:crop_rect", "0,0,0,0").unwrap();
    assert!(vcl(&p.encode_planar(&raw).unwrap()) == baseline);
    p.set("x264:annexb", "1").unwrap();
    assert!(vcl(&p.encode_planar(&raw).unwrap()) == baseline);
    for key in ["x264:interlaced", "x264:fake-interlaced"] {
        p.set(key, "1").unwrap();
        let file = p.encode_planar(&raw).unwrap();
        let config = PrimaryItem::parse(&file).unwrap().avc_config.unwrap();
        assert!(AvcEntry::parse(config).unwrap().interlaced());
        p.set(key, "0").unwrap();
    }
}

#[test]
fn sequence_without_repeated_headers_preserves_its_snapshot() {
    let raw = image();
    let mut p = X264Parameters::default();
    p.set("x264:repeat-headers", "0").unwrap();
    p.set("x264:threads", "2").unwrap();
    p.set("x264:qp", "0").unwrap();
    p.set("chroma", "444").unwrap();
    assert!(matches!(p.encode_planar(&raw), Err(Error::Encode)));
    let mut seq = p
        .sequence_encoder(96, 64, 1000, SequencePlays::Finite(1), ENCODE_COLOR)
        .unwrap();
    p.reset();
    let mut frame = image();
    seq.push_frame(&frame, 40).unwrap();
    frame.bytes.pop();
    assert!(seq.push_frame(&frame, 40).is_err());
    frame = image();
    frame.bytes.fill(101);
    seq.push_frame(&frame, 40).unwrap();
    frame.bytes.fill(33);
    seq.push_frame(&frame, 40).unwrap();
    drop(frame);
    let file = seq.finish().unwrap();
    let track = AvcTrack::parse(&file).unwrap();
    assert_eq!(track.samples().len(), 3);
    assert_eq!(track.sample_entry(0).unwrap().chroma(), 3);
    #[cfg(feature = "ffmpeg")]
    {
        let mut decoder =
            heif_avc::SequenceDecoder::with_backend(&file, 1, 1, heif_avc::DecoderBackend::Ffmpeg)
                .unwrap();
        for expected in [
            &raw.bytes[..],
            &vec![101; raw.bytes.len()],
            &vec![33; raw.bytes.len()],
        ] {
            let decoded = decoder.next().unwrap().unwrap();
            assert!(decoded.image.bytes == expected);
        }
    }
}

fn sequence(p: &X264Parameters, raw: &PlanarImage) -> Result<Vec<u8>, Error> {
    let mut encoder = p.sequence_encoder(96, 64, 1000, SequencePlays::Finite(1), ENCODE_COLOR)?;
    for _ in 0..3 {
        encoder.push_frame(raw, 40)?;
    }
    encoder.finish()
}

fn sequence_vcl(file: &[u8]) -> Vec<Vec<u8>> {
    let track = AvcTrack::parse(file).unwrap();
    assert_eq!(track.samples().len(), 3);
    track
        .samples()
        .iter()
        .map(|s| packet_vcl(s.bytes))
        .collect()
}

fn check_interlaced(rust: &[u8], native: &[u8], movie: bool, _settings: &[&str]) {
    for file in [rust, native] {
        if movie {
            let track = AvcTrack::parse(file).unwrap();
            assert!(track.sample_entry(0).unwrap().interlaced());
        } else {
            let config = PrimaryItem::parse(file).unwrap().avc_config.unwrap();
            assert!(AvcEntry::parse(config).unwrap().interlaced());
        }
    }
    #[cfg(feature = "ffmpeg")]
    {
        use heif_avc::{DecoderBackend::Ffmpeg, SequenceDecoder, decode_planar_with_backend};
        if movie {
            let open = |file| SequenceDecoder::with_backend(file, 1, 1, Ffmpeg).unwrap();
            let (mut a, mut b) = (open(rust), open(native));
            for _ in 0..3 {
                let left = a.next().unwrap().unwrap();
                let right = b.next().unwrap().unwrap();
                assert_eq!(a.last_field_order(), b.last_field_order());
                if _settings.contains(&"x264:tff") {
                    assert_eq!(a.last_field_order(), Some(heif_avc::FieldOrder::TopFirst));
                }
                if _settings.contains(&"x264:bff") {
                    assert_eq!(
                        a.last_field_order(),
                        Some(heif_avc::FieldOrder::BottomFirst)
                    );
                }
                assert!(left.image.bytes == right.image.bytes);
            }
            assert!(a.next().is_none() && b.next().is_none());
        } else {
            let a = decode_planar_with_backend(rust, Ffmpeg).unwrap();
            let b = decode_planar_with_backend(native, Ffmpeg).unwrap();
            assert_eq!((a.width, a.height), (96, 64));
            assert!(a.bytes == b.bytes);
        }
    }
}

#[test]
#[ignore = "requires the pinned AVC build from benchmarks/sequence/build-avc.sh"]
fn upstream_p1111_x264_encode() {
    use std::{
        env, fs,
        io::Write,
        path::PathBuf,
        process::{Command, Stdio},
    };
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let work = env::var_os("AVC_WORK").map_or_else(|| root.join("target/avc"), |s| root.join(s));
    let oracle = work.join("oracle");
    let lib = oracle.join("libheif");
    let src = root.join("target/libheif-bench/libheif-1.23.7");
    let dir = work.join(format!("parameter-test-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let exe = dir.join("probe");
    let ok = Command::new(env::var_os("CXX").unwrap_or_else(|| "c++".into()))
        .arg("-std=c++17")
        .arg("-I")
        .arg(&oracle)
        .arg("-I")
        .arg(src.join("libheif/api"))
        .arg("-I")
        .arg(src.join("include"))
        .arg("tests/x264_reference.cc")
        .arg("-L")
        .arg(&lib)
        .arg(format!("-Wl,--disable-new-dtags,-rpath,{}", lib.display()))
        .arg("-lheif")
        .arg("-o")
        .arg(&exe)
        .status()
        .unwrap();
    assert!(ok.success());
    let file = dir.join("out.heif");
    let mut csv = String::from("mode,settings,reference,rust,vcl_equal\n");
    for settings in [
        &[][..],
        &["quality", "0"],
        &["quality", "100"],
        &["lossless", "true"],
        &["lossless", "1", "x264:qp", "0"],
        &["tu-intra-depth", "1"],
        &["tu-intra-depth", "4"],
        &["complexity", "59"],
        &["complexity", "60"],
        &["complexity", "100"],
        &["chroma", "422"],
        &["chroma", "444"],
        &["preset", "ultrafast", "tune", "psnr"],
        &["x264:crf", "31", "quality", "45"],
        &["quality", "45", "x264:crf", "31"],
        &["x264:crf", "31", "quality", "45", "x264:crf", "19"],
        &["x264:qp", "not-a-number"],
        &["x264:unknown", "1"],
        &["x264:", "1"],
        &["x264:qp", "bad", "x264:qp", "23"],
        &["x264:qp", "23", "x264:qp", "bad"],
        &["x264:qp", "24", "@lossless", "1"],
        &["@lossless", "1", "x264:qp", "24"],
        &["x264:qp", "24", "@lossless", "1", "@lossless", "0"],
        &["x264:crf", "19", "x264:qp", "22", "@quality", "77"],
        &["x264:qp", "22", "x264:crf", "19", "@quality", "77"],
        &["x264:crf", "20", "@quality", "45", "x264:crf", "33"],
        &["@quality", "45", "x264:crf", "33", "@quality", "45"],
        &[
            "x264:unknown",
            "1",
            "quality",
            "90",
            "chroma",
            "444",
            "@reset",
            "1",
        ],
        &["x264:input-res", "128x128"],
        &["x264:input-csp", "i444"],
        &["x264:bitdepth", "10"],
        &["x264:output-depth", "10"],
        &["x264:crop-rect", "2,2,0,0"],
        &["x264:crop-rect", "2,2,0,0", "x264:crop_rect", "0,0,0,0"],
        &["x264:interlaced", "1"],
        &["x264:fake-interlaced", "1"],
        &["x264:tff", "1", "x264:pic-struct", "1"],
        &["x264:bff", "1", "x264:pic-struct", "1"],
        &["@source", "420p10", "chroma", "420", "x264:interlaced", "1"],
        &[
            "@source",
            "422p10",
            "chroma",
            "422",
            "x264:fake-interlaced",
            "1",
        ],
        &[
            "@sequence",
            "1",
            "x264:fps",
            "25/1",
            "x264:threads",
            "1",
            "x264:interlaced",
            "1",
        ],
        &[
            "@sequence",
            "1",
            "x264:fps",
            "25/1",
            "x264:threads",
            "1",
            "x264:tff",
            "1",
            "x264:pic-struct",
            "1",
        ],
        &[
            "@sequence",
            "1",
            "x264:fps",
            "25/1",
            "x264:threads",
            "1",
            "x264:bff",
            "1",
            "x264:pic-struct",
            "1",
        ],
        &[
            "@sequence",
            "1",
            "x264:fps",
            "25/1",
            "x264:threads",
            "1",
            "x264:fake-interlaced",
            "1",
        ],
        &["x264:annexb", "1"],
        &["x264:slices", "2"],
        &["x264:threads", "2"],
        &["x264:sar", "2:1"],
        &["x264:repeat-headers", "0"],
        &["x264:global-header", "1"],
        &["x264:no-repeat-headers", "1"],
        &["x264:repeat-headers", "0", "x264:global-header", "0"],
        &[
            "@sequence",
            "1",
            "x264:qp",
            "20",
            "x264:repeat-headers",
            "0",
        ],
        &[
            "@sequence",
            "1",
            "x264:qp",
            "20",
            "x264:global-header",
            "1",
            "x264:threads",
            "2",
        ],
        &[
            "@sequence",
            "1",
            "x264:qp",
            "20",
            "x264:no-repeat-headers",
            "1",
            "x264:keyint",
            "1",
        ],
        &["@source", "420", "chroma", "422", "x264:qp", "0"],
        &[
            "@source",
            "420",
            "chroma",
            "422",
            "x264:qp",
            "0",
            "@preferred",
            "1",
        ],
        &["@source", "422", "chroma", "420", "x264:qp", "0"],
        &[
            "@source",
            "422",
            "chroma",
            "420",
            "x264:qp",
            "0",
            "@preferred",
            "1",
        ],
        &["@source", "420p10", "chroma", "422", "x264:qp", "0"],
        &[
            "@source",
            "420p10",
            "chroma",
            "422",
            "x264:qp",
            "0",
            "@preferred",
            "1",
        ],
        &["@source", "422p10", "chroma", "420", "x264:qp", "0"],
        &[
            "@source",
            "422p10",
            "chroma",
            "420",
            "x264:qp",
            "0",
            "@preferred",
            "1",
        ],
    ] {
        let mut raw = image();
        let mut p = X264Parameters::default();
        let mut movie = false;
        for pair in settings.chunks_exact(2) {
            match pair[0] {
                "@quality" => p.set_quality(pair[1].parse().unwrap()).unwrap(),
                "@lossless" => p.set_lossless(pair[1] == "1").unwrap(),
                "@reset" => p.reset(),
                "@sequence" => movie = true,
                "@source" => raw = sampled_image(pair[1]),
                "@preferred" => p.set_only_use_preferred_chroma_algorithm(true),
                name => p.set(name, pair[1]).unwrap(),
            }
        }
        let mut child = Command::new(&exe)
            .arg(&file)
            .args(settings)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(&raw.bytes).unwrap();
        let reference = child.wait_with_output().unwrap();
        let fields = String::from_utf8(reference.stdout).unwrap();
        assert_eq!(fields.lines().count(), X264Parameters::NAMES.len());
        for line in fields.lines() {
            let mut values = line.split_whitespace();
            let key = values.next().unwrap();
            assert_eq!(p.has_default(key), values.next() == Some("1"));
            assert_eq!(
                p.get(key).unwrap(),
                values.next().unwrap(),
                "{settings:?} {key}"
            );
        }
        let encoded = if movie {
            sequence(&p, &raw)
        } else {
            p.encode_planar(&raw)
        };
        let reference_status = match reference.status.code() {
            Some(0) => "ok",
            Some(2) => "unsupported",
            Some(3) => "invalid",
            Some(4) => "encode-error",
            _ => panic!("{settings:?} {:?}", reference.status),
        };
        let rust_status = match &encoded {
            Ok(_) => "ok",
            Err(Error::Unsupported(_)) => "unsupported",
            Err(Error::Invalid(_)) => "invalid",
            Err(Error::Encode) => "encode-error",
            Err(e) => panic!("{settings:?} {e}"),
        };
        let mut equal = "";
        assert_eq!(reference_status, rust_status, "{settings:?}");
        if let Ok(bytes) = encoded {
            let native = fs::read(&file).unwrap();
            if movie {
                assert!(
                    sequence_vcl(&bytes) == sequence_vcl(&native),
                    "{settings:?}"
                );
            } else {
                assert!(vcl(&bytes) == vcl(&native), "{settings:?}");
            }
            if settings.iter().any(|s| {
                matches!(
                    *s,
                    "x264:interlaced" | "x264:fake-interlaced" | "x264:tff" | "x264:bff"
                )
            }) {
                check_interlaced(&bytes, &native, movie, settings);
            }
            equal = "true";
        }
        let mode = if movie { "sequence" } else { "still" };
        let options = settings
            .chunks_exact(2)
            .map(|pair| format!("{}={}", pair[0], pair[1]))
            .collect::<Vec<_>>()
            .join(" ");
        csv += &format!("{mode},\"{options}\",{reference_status},{rust_status},{equal}\n");
    }
    if let Some(path) = env::var_os("X264_PARAMETER_CSV") {
        fs::write(path, csv).unwrap();
    }
    #[cfg(feature = "ffmpeg")]
    check_default_fps(&exe, &file);
    fs::remove_dir_all(dir).unwrap();
}

// The reference supplies the sample duration as the numerator and the
// track timescale as the denominator. Check the actual SPS as well as the
// container timeline. Do not carry this inversion into the Rust defaults.
#[cfg(feature = "ffmpeg")]
fn check_default_fps(exe: &std::path::Path, file: &std::path::Path) {
    use std::{
        fs,
        io::Write,
        process::{Command, Stdio},
    };
    let mut csv = String::from("mode,host,duration,timescale,num_units_in_tick,time_scale\n");
    let raw = image();
    for (name, fps) in [("automatic", None), ("explicit", Some("25/1"))] {
        let mut p = X264Parameters::default();
        let mut probe = Command::new(exe);
        probe.arg(file).args(["@sequence", "1"]);
        let mut set = |key: &str, value: &str| {
            p.set(key, value).unwrap();
            probe.args([key, value]);
        };
        set("x264:threads", "1");
        set("x264:interlaced", "1");
        if let Some(value) = fps {
            set("x264:fps", value);
        }
        let mut child = probe
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(&raw.bytes).unwrap();
        assert!(child.wait().unwrap().success());
        let native = fs::read(file).unwrap();
        let bytes = sequence(&p, &raw).unwrap();
        assert_eq!(sequence_vcl(&bytes) == sequence_vcl(&native), fps.is_some());
        for (host, data) in [("upstream", &native), ("rust", &bytes)] {
            let track = AvcTrack::parse(data).unwrap();
            assert!(track.samples().iter().all(|s| s.duration == 40));
            fs::write(file, data).unwrap();
            let output = Command::new("ffmpeg")
                .args(["-hide_banner", "-loglevel", "info", "-i"])
                .arg(file)
                .args([
                    "-map",
                    "0:v:0",
                    "-c:v",
                    "copy",
                    "-bsf:v",
                    "trace_headers",
                    "-f",
                    "null",
                    "-",
                ])
                .output()
                .unwrap();
            assert!(output.status.success());
            let log = String::from_utf8_lossy(&output.stderr);
            let value = |tag: &str| -> u32 {
                log.lines()
                    .find(|l| l.split_whitespace().any(|w| w == tag))
                    .unwrap()
                    .split_whitespace()
                    .last()
                    .unwrap()
                    .parse()
                    .unwrap()
            };
            let (tick, time) = (value("num_units_in_tick"), value("time_scale"));
            assert_eq!(
                (tick, time),
                if host == "upstream" && fps.is_none() {
                    (25, 2)
                } else {
                    (1, 50)
                }
            );
            csv += &format!("{name},{host},40,1000,{tick},{time}\n");
        }
    }
    if let Some(path) = std::env::var_os("X264_TIMING_CSV") {
        fs::write(path, csv).unwrap();
    }
}
