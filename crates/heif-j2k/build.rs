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
        .arg(out.join("j2k.o"));
    let mut libs = vec![("libopenjp2 >= 2.5", "openjp2")];
    if cfg!(feature = "openjph") {
        compiler.arg("-DHEIF_OPENJPH");
        libs.push(("openjph >= 0.12", "openjph"));
    }
    if cfg!(feature = "ffmpeg") {
        compiler.arg("-DHEIF_FFMPEG");
        libs.extend([("libavcodec", "avcodec"), ("libavutil", "avutil")]);
    }
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=heif_j2k");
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
        "compiling JPEG 2000 adapter"
    );
    assert!(
        Command::new(env::var_os("AR").unwrap_or_else(|| "ar".into()))
            .arg("crs")
            .arg(out.join("libheif_j2k.a"))
            .arg(out.join("j2k.o"))
            .status()
            .unwrap()
            .success()
    );
}
