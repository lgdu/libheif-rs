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
    let mut data = item.data.as_ref();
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
    for (name, value) in [("x264:qp", "unknown"), ("x264:missing", "0")] {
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
    let raw = image();
    let file = dir.join("out.heif");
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
    ] {
        let mut p = X264Parameters::default();
        for pair in settings.chunks_exact(2) {
            p.set(pair[0], pair[1]).unwrap();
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
        let encoded = p.encode_planar(&raw);
        if reference.status.code() == Some(2) {
            assert!(matches!(encoded, Err(Error::Unsupported(_))));
            continue;
        }
        assert!(reference.status.success(), "{settings:?}");
        assert!(
            vcl(&encoded.unwrap()) == vcl(&fs::read(&file).unwrap()),
            "{settings:?}"
        );
    }
    fs::remove_dir_all(dir).unwrap();
}
