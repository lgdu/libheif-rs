// SPDX-License-Identifier: LGPL-3.0-or-later
fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        println!("cargo:rustc-cdylib-link-arg=-Wl,-soname,libheif.so.1");
    }
    println!("cargo:rerun-if-env-changed=HEIF_RS_DISABLED");
    let disabled = std::env::var("HEIF_RS_DISABLED").unwrap_or_default();
    let browser = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("emscripten");
    for option in [
        "libde265",
        "dav1d",
        "aom_encoder",
        "x265",
        "multithreading",
        "parallel_tiles",
    ] {
        println!("cargo:rustc-check-cfg=cfg(heif_no_{option})");
        if (browser && option != "libde265") || disabled.split(',').any(|v| v == option) {
            println!("cargo:rustc-cfg=heif_no_{option}");
        }
    }
    println!("cargo:rustc-check-cfg=cfg(heif_sharpyuv)");
    // The pixel crate owns the implementation and any native linkage.
    if !disabled.split(',').any(|v| v == "sharpyuv") {
        println!("cargo:rustc-cfg=heif_sharpyuv");
    }
}
