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
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let object = out.join(format!("{source}.o"));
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
            "-I"
        ])
        .arg(codec_dir(codec, "includedir"))
        .arg("-c")
        .arg(format!("src/{source}.c"))
        .arg("-o")
        .arg(&object)
        .status()
        .expect("C compiler required")
        .success()
    );
    assert!(
        Command::new(env::var_os("AR").unwrap_or_else(|| "ar".into()))
            .arg("crs")
            .arg(out.join(format!("libheif_{codec}_bridge.a")))
            .arg(object)
            .status()
            .expect("archiver required")
            .success()
    );
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=heif_{codec}_bridge");
    link(codec, codec);
}
