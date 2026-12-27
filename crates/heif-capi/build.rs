// SPDX-License-Identifier: LGPL-3.0-or-later
fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        println!("cargo:rustc-cdylib-link-arg=-Wl,-soname,libheif.so.1");
    }
    for name in [
        "HEIF_RS_DISABLED",
        "HEIF_RS_SHARPYUV_DIR",
        "HEIF_RS_STATIC_SHARPYUV",
    ] {
        println!("cargo:rerun-if-env-changed={name}");
    }
    let disabled = std::env::var("HEIF_RS_DISABLED").unwrap_or_default();
    for option in [
        "libde265",
        "dav1d",
        "aom_encoder",
        "x265",
        "multithreading",
        "parallel_tiles",
    ] {
        println!("cargo:rustc-check-cfg=cfg(heif_no_{option})");
        if disabled.split(',').any(|v| v == option) {
            println!("cargo:rustc-cfg=heif_no_{option}");
        }
    }
    println!("cargo:rustc-check-cfg=cfg(heif_sharpyuv)");
    if let Ok(path) = std::env::var("HEIF_RS_SHARPYUV_DIR") {
        if !path.is_empty() {
            let mode = if std::env::var("HEIF_RS_STATIC_SHARPYUV").as_deref() == Ok("ON") {
                "static"
            } else {
                "dylib"
            };
            println!("cargo:rustc-cfg=heif_sharpyuv");
            println!("cargo:rustc-link-search=native={path}");
            println!("cargo:rustc-link-lib={mode}=sharpyuv");
        }
    }
}
