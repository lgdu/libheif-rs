// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_core::{ItemError, PrimaryItem};
use heif_j2k::{Codestream, Error, Format, J2kParameters, decode_planar};
use heif_pixels::ChromaFilter;

mod support;
use support::image;

fn info(file: &[u8]) -> Codestream {
    Codestream::parse(&PrimaryItem::parse(file).unwrap().data).unwrap()
}

#[test]
fn openjpeg_uses_dedicated_quality_and_lossless() {
    let mut p = J2kParameters::openjpeg();
    assert_eq!(p.get("chroma").unwrap(), "undefined");
    assert!(!p.has_default("chroma"));
    for name in ["quality", "lossless", "num_decompositions"] {
        assert!(matches!(
            p.get(name),
            Err(Error::Container(ItemError::Unsupported(_)))
        ));
        assert!(p.set(name, "1").is_err());
    }
    assert!(p.lossless());
    assert_eq!(p.quality(), 70);
    assert!(p.set_quality(-1).is_err());
    assert!(p.set_quality(101).is_err());
    assert_eq!(p.quality(), 70);
    let src = image(Format::I444);
    p.set_quality(0).unwrap();
    let file = p.encode_planar(&src).unwrap();
    assert!(info(&file).reversible);
    assert!(decode_planar(&file).unwrap().bytes == src.bytes);
    p.set_lossless(false).unwrap();
    let low = p.encode_planar(&src).unwrap();
    assert!(!info(&low).reversible);
    p.set_quality(100).unwrap();
    let high = p.encode_planar(&src).unwrap();
    assert!(!info(&high).reversible);
    assert!(high.len() > low.len());
}

#[test]
fn requested_chroma_is_applied_before_encoding() {
    let mut p = J2kParameters::openjpeg();
    let src = image(Format::I420p10);
    let full = src
        .resample_chroma(Format::I444p10, ChromaFilter::Bilinear)
        .unwrap();
    let got = decode_planar(&p.encode_planar(&src).unwrap()).unwrap();
    assert_eq!(got.format, Format::I444p10);
    assert!(got.bytes == full.bytes);
    let half = full
        .resample_chroma(Format::I422p10, ChromaFilter::Average)
        .unwrap();
    p.set("chroma", "422").unwrap();
    assert!(p.set("chroma", "undefined").is_err());
    assert_eq!(p.get("chroma").unwrap(), "422");
    assert!(!p.only_use_preferred_chroma_algorithm());
    let default = decode_planar(&p.encode_planar(&src).unwrap()).unwrap();
    assert!(default.bytes == src.convert_encoder_chroma(2, false).unwrap().unwrap().bytes);
    assert!(default.bytes != half.bytes);
    p.set_only_use_preferred_chroma_algorithm(true);
    for input in [&src, &full] {
        let got = decode_planar(&p.encode_planar(input).unwrap()).unwrap();
        assert_eq!(got.format, Format::I422p10);
        assert!(got.bytes == half.bytes);
    }
    p.set("chroma", "420").unwrap();
    let mono = image(Format::I400p12);
    let got = decode_planar(&p.encode_planar(&mono).unwrap()).unwrap();
    assert_eq!(got.format, Format::I400p12);
    assert!(got.bytes == mono.bytes);
}

#[test]
fn openjph_descriptor_and_bounds() {
    let mut p = J2kParameters::openjph();
    for (name, value) in [
        ("lossless", "0"),
        ("chroma", "444"),
        ("num_decompositions", "5"),
        ("progression_order", "RPCL"),
        ("tile_size", "0,0"),
        ("block_dimensions", "64,64"),
    ] {
        assert!(p.has_default(name));
        assert_eq!(p.get(name).unwrap(), value);
    }
    assert!(!p.has_default("codestream_comment"));
    assert_eq!(p.get("codestream_comment").unwrap(), "");
    for name in ["quality", "tilepart_division", "tlm_marker"] {
        assert!(matches!(
            p.get(name),
            Err(Error::Container(ItemError::Unsupported(_)))
        ));
        assert!(p.set(name, "1").is_err());
    }
    for (name, value) in [
        ("chroma", "400"),
        ("num_decompositions", "-1"),
        ("num_decompositions", "33"),
        ("progression_order", "rpcl"),
        ("tile_size", "0,0"),
        ("tile_size", "1,"),
        ("tile_size", "1,-1"),
        ("tile_size", "4294967296,1"),
        ("block_dimensions", "32"),
        ("block_dimensions", "3,4"),
        ("block_dimensions", "128,64"),
        ("codestream_comment", "a\0b"),
    ] {
        let before = p.get(name).unwrap();
        assert!(p.set(name, value).is_err(), "{name}={value}");
        assert_eq!(p.get(name).unwrap(), before);
    }
    p.set("tile_size", " +64px,48").unwrap();
    assert_eq!(p.get("tile_size").unwrap(), "64,48");
    p.set("block_dimensions", "4,1024").unwrap();
    assert_eq!(p.get("block_dimensions").unwrap(), "4,1024");
    p.set("num_decompositions", " +32levels").unwrap();
    assert_eq!(p.get("num_decompositions").unwrap(), "32");
    p.set("num_decompositions", "0").unwrap();
    p.set("lossless", "true").unwrap();
    assert!(p.lossless());
    assert!(p.encode_planar(&image(Format::I444)).is_err());
    p.set("lossless", "TRUE").unwrap();
    assert!(!p.lossless());
    assert!(p.set("codestream_comment", &"a".repeat(65532)).is_err());
}

#[cfg(feature = "openjph")]
#[test]
fn openjph_coding_controls_reach_the_native_stream() {
    let src = image(Format::I444);
    let mut base = J2kParameters::openjph();
    let file = base.encode_planar(&src).unwrap();
    base.set("codestream_comment", "retained").unwrap();
    assert_eq!(base.get("codestream_comment").unwrap(), "retained");
    assert!(file == base.encode_planar(&src).unwrap());
    let base_markers = support::marker_counts(&PrimaryItem::parse(&file).unwrap().data);
    assert_eq!(base_markers[0x55], 0);

    let mut p = J2kParameters::openjph_with_tile_parts();
    assert_eq!(p.get("tlm_marker").unwrap(), "0");
    assert_eq!(p.get("tilepart_division").unwrap(), "none");
    assert!(p.set("tilepart_division", "unknown").is_err());
    let original = p.encode_planar(&src).unwrap();
    p.set_quality(-1).unwrap();
    assert_eq!(p.quality(), -1);
    assert!(original == p.encode_planar(&src).unwrap());
    for (name, value) in [
        ("lossless", "1"),
        ("num_decompositions", "3"),
        ("progression_order", "RLCP"),
        ("codestream_comment", "parameter-test"),
        ("tile_size", "64,48"),
        ("block_dimensions", "32,32"),
        ("tlm_marker", "1"),
        ("tilepart_division", "resolution"),
    ] {
        p.set(name, value).unwrap();
        assert_eq!(p.get(name).unwrap(), value);
    }
    let file = p.encode_planar(&src).unwrap();
    let s = info(&file);
    assert!(s.high_throughput && s.reversible);
    assert_eq!(
        (
            s.tile_width,
            s.tile_height,
            s.levels,
            s.progression,
            s.block_size
        ),
        (64, 48, 3, 1, (32, 32))
    );
    let packet = PrimaryItem::parse(&file).unwrap().data;
    assert!(packet.windows(14).any(|w| w == b"parameter-test"));
    let markers = support::marker_counts(&packet);
    assert_eq!(markers[0x55], 1);
    assert_eq!(markers[0x90], 16);
    assert_eq!(markers[0x64], base_markers[0x64] + 1);
    assert!(decode_planar(&file).unwrap().bytes == src.bytes);
    p.set("codestream_comment", "").unwrap();
    p.set("chroma", "420").unwrap();
    let file = p.encode_planar(&src).unwrap();
    assert_eq!(info(&file).chroma, 1);
    assert!(!file.windows(14).any(|w| w == b"parameter-test"));
    p.set("tile_size", "1,1").unwrap();
    assert!(matches!(
        p.encode_planar(&src),
        Err(Error::Container(ItemError::Limit))
    ));
}

#[cfg(feature = "openjph")]
#[test]
#[ignore = "requires the pinned libheif from benchmarks/sequence/build-j2k.sh"]
fn upstream_p1111_j2k_encode() {
    use std::{env, fs, path::PathBuf, process::Command};
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let work = env::var_os("J2K_WORK").map_or_else(|| root.join("target/j2k"), |s| root.join(s));
    let exe =
        env::var_os("J2K_REFERENCE").map_or_else(|| work.join("j2k-reference"), |s| root.join(s));
    let dir = env::temp_dir().join(format!("j2k-parameter-test-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    for (codec, input, settings) in [
        ("j2k", Format::I444, &[][..]),
        ("j2k", Format::I420p10, &[]),
        ("j2k", Format::I422, &["chroma", "420"]),
        ("j2k", Format::I422p10, &["chroma", "420"]),
        ("j2k", Format::I422p12, &["chroma", "420"]),
        ("j2k", Format::I420, &["chroma", "422"]),
        ("j2k", Format::I420p10, &["chroma", "422"]),
        ("j2k", Format::I420p12, &["chroma", "422"]),
        (
            "j2k",
            Format::I422,
            &["chroma", "420", "--preferred-chroma", "1"],
        ),
        ("j2k", Format::I444p12, &["chroma", "422"]),
        ("j2k", Format::I444, &["--quality", "43"]),
        ("j2k", Format::I444, &["--lossless", "0", "--quality", "0"]),
        (
            "j2k",
            Format::I444,
            &["--quality", "100", "--lossless", "0"],
        ),
        ("ht", Format::I444, &[]),
        ("ht", Format::I420p10, &[]),
        ("ht", Format::I444, &["--quality", "100"]),
        ("ht", Format::I444, &["lossless", "true"]),
        ("ht", Format::I444p10, &["chroma", "422"]),
        ("ht", Format::I444, &["chroma", "420", "--lossless", "1"]),
        ("ht", Format::I444, &["num_decompositions", "3"]),
        ("ht", Format::I444, &["progression_order", "LRCP"]),
        ("ht", Format::I444, &["progression_order", "RLCP"]),
        ("ht", Format::I444, &["progression_order", "PCRL"]),
        ("ht", Format::I444, &["progression_order", "CPRL"]),
        ("ht", Format::I444, &["block_dimensions", "32,32"]),
        ("ht", Format::I444, &["tile_size", "64,48"]),
        ("ht", Format::I444, &["codestream_comment", "test-abc"]),
        (
            "ht",
            Format::I444,
            &[
                "num_decompositions",
                "3",
                "lossless",
                "1",
                "tile_size",
                "64,48",
                "progression_order",
                "RLCP",
                "block_dimensions",
                "32,32",
                "codestream_comment",
                "test-abc",
            ],
        ),
    ] {
        let mut p = if codec == "ht" {
            J2kParameters::openjph()
        } else {
            J2kParameters::openjpeg()
        };
        for pair in settings.chunks_exact(2) {
            match pair[0] {
                "--preferred-chroma" => p.set_only_use_preferred_chroma_algorithm(pair[1] == "1"),
                "--quality" => p.set_quality(pair[1].parse().unwrap()).unwrap(),
                "--lossless" => p.set_lossless(pair[1] == "1").unwrap(),
                name => p.set(name, pair[1]).unwrap(),
            }
        }
        let src = image(input);
        fs::write(dir.join("raw"), &src.bytes).unwrap();
        let status = Command::new(&exe)
            .current_dir(&dir)
            .args([
                "encode",
                "still",
                codec,
                "128",
                "96",
                &input.chroma_id().to_string(),
                &input.bit_depth().to_string(),
                "parameters",
                "out.heif",
            ])
            .args(settings)
            .status()
            .unwrap();
        assert!(status.success(), "{codec} {input:?} {settings:?}");
        let reference = fs::read(dir.join("out.heif")).unwrap();
        let rust = p.encode_planar(&src).unwrap();
        let a = PrimaryItem::parse(&reference).unwrap().data;
        let b = PrimaryItem::parse(&rust).unwrap().data;
        let original = decode_planar(&reference).unwrap();
        let decoded = decode_planar(&rust).unwrap();
        assert_eq!(original.format, decoded.format);
        println!(
            "{codec} {input:?} {settings:?} bytes={}/{} packet={} pixels={}",
            a.len(),
            b.len(),
            a == b,
            original.bytes == decoded.bytes
        );
        assert!(
            a == b && original.bytes == decoded.bytes,
            "{codec} {input:?} {settings:?}: {} vs {} bytes, first mismatch {:?}",
            a.len(),
            b.len(),
            a.iter().zip(b.iter()).position(|(x, y)| x != y)
        );
    }
    fs::remove_dir_all(dir).unwrap();
}
