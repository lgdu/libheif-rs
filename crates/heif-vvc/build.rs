// SPDX-License-Identifier: LGPL-3.0-or-later
use std::{env, path::PathBuf, process::Command};

fn pkg(name: &str, flag: &str) -> String {
    let out = Command::new("pkg-config")
        .args([flag, name])
        .output()
        .expect("install pkg-config");
    assert!(
        out.status.success(),
        "install {name} development files or set PKG_CONFIG_PATH"
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

fn main() {
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    for key in ["PKG_CONFIG_PATH", "PKG_CONFIG_LIBDIR", "CXX", "AR"] {
        println!("cargo:rerun-if-env-changed={key}");
    }
    println!("cargo:rerun-if-changed=bridge.cc");
    let mut compiler = Command::new(env::var_os("CXX").unwrap_or_else(|| "c++".into()));
    compiler
        .args([
            "-std=c++17",
            "-O2",
            "-fPIC",
            "-Wall",
            "-Wextra",
            "-c",
            "bridge.cc",
            "-o",
        ])
        .arg(out.join("vvc.o"));
    let mut libs = Vec::new();
    if cfg!(feature = "vvdec") {
        compiler.arg("-DHEIF_VVDEC");
        libs.push(("libvvdec >= 2.3", "vvdec"));
    }
    if cfg!(feature = "vvenc") {
        compiler.arg("-DHEIF_VVENC");
        libs.push(("libvvenc >= 1.13", "vvenc"));
    }
    if cfg!(feature = "uvg266") {
        compiler.arg("-DHEIF_UVG");
        libs.push(("uvg266", "uvg266"));
    }
    if cfg!(feature = "ffmpeg") {
        compiler.arg("-DHEIF_FFMPEG");
        libs.extend([("libavcodec", "avcodec"), ("libavutil", "avutil")]);
    }
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=heif_vvc");
    for (pkg_name, lib) in libs {
        compiler.args(pkg(pkg_name, "--cflags").split_whitespace());
        println!(
            "cargo:rustc-link-search=native={}",
            pkg(pkg_name, "--variable=libdir")
        );
        println!("cargo:rustc-link-lib={lib}");
    }
    let cxx = if env::var("CARGO_CFG_TARGET_VENDOR").unwrap() == "apple" {
        "c++"
    } else {
        "stdc++"
    };
    println!("cargo:rustc-link-lib={cxx}");
    assert!(
        compiler.status().unwrap().success(),
        "compiling VVC adapter"
    );
    assert!(
        Command::new(env::var_os("AR").unwrap_or_else(|| "ar".into()))
            .arg("crs")
            .arg(out.join("libheif_vvc.a"))
            .arg(out.join("vvc.o"))
            .status()
            .unwrap()
            .success()
    );
}
