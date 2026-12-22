// SPDX-License-Identifier: LGPL-3.0-or-later
use std::{env, process::Command};

fn main() {
    for key in ["PKG_CONFIG_PATH", "PKG_CONFIG_LIBDIR"] {
        println!("cargo:rerun-if-env-changed={key}");
    }
    let result = Command::new("pkg-config")
        .args(["--variable=libdir", "libde265 >= 1.0.7"])
        .output()
        .expect("install pkg-config to locate libde265");
    assert!(
        result.status.success(),
        "install libde265-dev >= 1.0.7 or set PKG_CONFIG_PATH"
    );
    println!(
        "cargo:rustc-link-search=native={}",
        String::from_utf8(result.stdout).unwrap().trim()
    );
    println!("cargo:rustc-link-lib=dylib=de265");
    let compiler = Command::new(env::var_os("RUSTC").unwrap())
        .arg("--version")
        .output()
        .expect("read rustc version");
    println!(
        "cargo:rustc-env=HEIF_RUSTC={}",
        String::from_utf8_lossy(&compiler.stdout).trim()
    );
}
