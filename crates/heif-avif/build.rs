// SPDX-License-Identifier: LGPL-3.0-or-later
use std::{env, path::PathBuf, process::Command};

fn dav1d_dir(name: &str) -> String {
    let output = Command::new("pkg-config")
        .args([format!("--variable={name}"), "dav1d".to_owned()])
        .output()
        .expect("install pkg-config to locate dav1d");
    assert!(
        output.status.success(),
        "install libdav1d-dev or set PKG_CONFIG_PATH"
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn main() {
    let compiler = Command::new(env::var_os("RUSTC").unwrap())
        .arg("--version")
        .output()
        .expect("read rustc version");
    println!(
        "cargo:rustc-env=HEIF_RUSTC={}",
        String::from_utf8_lossy(&compiler.stdout).trim()
    );
    println!("cargo:rerun-if-changed=src/bridge.c");
    for key in ["PKG_CONFIG_PATH", "PKG_CONFIG_LIBDIR", "CC", "AR"] {
        println!("cargo:rerun-if-env-changed={key}");
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let object = out.join("bridge.o");
    let mut cc = Command::new(env::var_os("CC").unwrap_or_else(|| "cc".into()));
    if env::var_os("CARGO_FEATURE_BENCH").is_some() {
        cc.arg("-DHEIF_BENCH");
    }
    assert!(
        cc.args(["-O3", "-std=c11", "-Wall", "-Wextra", "-fPIC", "-I"])
            .arg(dav1d_dir("includedir"))
            .args(["-c", "src/bridge.c", "-o"])
            .arg(&object)
            .status()
            .expect("C compiler required")
            .success()
    );
    assert!(
        Command::new(env::var_os("AR").unwrap_or_else(|| "ar".into()))
            .arg("crs")
            .arg(out.join("libheif_dav1d_bridge.a"))
            .arg(object)
            .status()
            .expect("archiver required")
            .success()
    );
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=heif_dav1d_bridge");
    println!("cargo:rustc-link-search=native={}", dav1d_dir("libdir"));
    println!("cargo:rustc-link-lib=dylib=dav1d");
}
