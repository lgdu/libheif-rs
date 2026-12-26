// SPDX-License-Identifier: LGPL-3.0-or-later
use std::{env, path::PathBuf, process::Command};

fn codec_dir(codec: &str, name: &str) -> String {
    let output = Command::new("pkg-config")
        .args([format!("--variable={name}"), codec.to_owned()])
        .output()
        .expect("install pkg-config to locate the codec");
    assert!(
        output.status.success(),
        "install {codec} development files or set PKG_CONFIG_PATH"
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

pub fn init() {
    // Shared Rust sources are compiled against one codec adapter at a time.
    println!("cargo:rustc-check-cfg=cfg(heif_av1)");
    if env::var("CARGO_PKG_NAME").as_deref() == Ok("heif-avif") {
        println!("cargo:rustc-cfg=heif_av1");
    }
    let compiler = Command::new(env::var_os("RUSTC").unwrap())
        .arg("--version")
        .output()
        .expect("read rustc version");
    println!(
        "cargo:rustc-env=HEIF_RUSTC={}",
        String::from_utf8_lossy(&compiler.stdout).trim()
    );
    println!("cargo:rerun-if-changed=../native/timing.h");
    println!("cargo:rerun-if-changed=../native/sequence.h");
    println!("cargo:rustc-check-cfg=cfg(heif_alt)");
    let av1 = env::var("CARGO_PKG_NAME").unwrap() == "heif-avif";
    println!("cargo:rustc-check-cfg=cfg(heif_jpeg)");
    let jpeg = env::var("CARGO_PKG_NAME").unwrap() == "heif-jpeg";
    if jpeg {
        println!("cargo:rustc-cfg=heif_jpeg");
    }
    let ffmpeg = env::var_os("CARGO_FEATURE_FFMPEG").is_some();
    let aom = av1 && env::var_os("CARGO_FEATURE_LIBAOM_DECODER").is_some();
    if ffmpeg || aom {
        println!("cargo:rustc-cfg=heif_alt");
        println!("cargo:rerun-if-changed=../native/decoder.c");
        let mut flags = Vec::new();
        if jpeg {
            flags.push("-DHEIF_JPEG".into());
        }
        if av1 {
            flags.extend([
                "-DHEIF_AV1".into(),
                "-I".into(),
                codec_dir("dav1d", "includedir"),
            ]);
        }
        if ffmpeg {
            flags.extend([
                "-DHEIF_FFMPEG".into(),
                "-I".into(),
                codec_dir("libavcodec", "includedir"),
                "-I".into(),
                codec_dir("libavutil", "includedir"),
            ]);
        }
        if aom {
            flags.extend([
                "-DHEIF_AOM".into(),
                "-I".into(),
                codec_dir("aom", "includedir"),
            ]);
        }
        compile(
            if av1 {
                "av1_alt"
            } else if jpeg {
                "jpeg_alt"
            } else {
                "hevc_alt"
            },
            "../native/decoder.c",
            &flags,
        );
        if ffmpeg {
            link("libavcodec", "avcodec");
            link("libavutil", "avutil");
        }
        if aom {
            link("aom", "aom");
        }
    }
    for key in ["PKG_CONFIG_PATH", "PKG_CONFIG_LIBDIR", "CC", "AR"] {
        println!("cargo:rerun-if-env-changed={key}");
    }
}

pub fn link(codec: &str, lib: &str) {
    println!(
        "cargo:rustc-link-search=native={}",
        codec_dir(codec, "libdir")
    );
    println!("cargo:rustc-link-lib=dylib={lib}");
}

pub fn build(codec: &str, source: &str) {
    println!("cargo:rerun-if-changed=src/{source}.c");
    compile(
        codec,
        &format!("src/{source}.c"),
        &["-I".into(), codec_dir(codec, "includedir")],
    );
    link(codec, if codec == "libjpeg" { "jpeg" } else { codec });
}

// pkg-config names can differ from the library name. These plugins use
// one common include root, except Kvazaar which exports "incdir".
#[allow(dead_code)]
pub fn build_encoder(codec: &str, source: &str) {
    let kvz = codec == "kvazaar";
    let mut flags = vec![
        "-I".into(),
        codec_dir(codec, if kvz { "incdir" } else { "includedir" }),
    ];
    if kvz {
        let version = Command::new("pkg-config")
            .args(["--modversion", codec])
            .output()
            .expect("Kvazaar version");
        assert!(version.status.success());
        flags.push(format!(
            "-DHEIF_KVZ_VERSION=\"{}\"",
            String::from_utf8(version.stdout).unwrap().trim()
        ));
    }
    println!("cargo:rerun-if-changed=src/{source}.c");
    compile(codec, &format!("src/{source}.c"), &flags);
    link(codec, codec);
}

fn compile(codec: &str, source: &str, flags: &[String]) {
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let object = out.join(format!("{codec}.o"));
    let mut cc = Command::new(env::var_os("CC").unwrap_or_else(|| "cc".into()));
    if env::var_os("CARGO_FEATURE_BENCH").is_some() {
        cc.arg("-DHEIF_BENCH");
    }
    assert!(
        cc.args([
            "-O3",
            "-std=c11",
            "-Wall",
            "-Wextra",
            "-fPIC",
            "-I../native",
        ])
        .args(flags)
        .arg("-c")
        .arg(source)
        .arg("-o")
        .arg(&object)
        .status()
        .expect("C compiler required")
        .success()
    );
    // ar replaces members by name and keeps obsolete objects from prior
    // builds. Rebuild this single-object archive when the bridge changes.
    let archive = out.join(format!("libheif_{codec}_bridge.a"));
    if archive.exists() {
        std::fs::remove_file(&archive).expect("replace cached native bridge");
    }
    assert!(
        Command::new(env::var_os("AR").unwrap_or_else(|| "ar".into()))
            .arg("crs")
            .arg(archive)
            .arg(object)
            .status()
            .expect("archiver required")
            .success()
    );
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=heif_{codec}_bridge");
}
