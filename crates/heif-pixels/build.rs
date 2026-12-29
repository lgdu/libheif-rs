// SPDX-License-Identifier: LGPL-3.0-or-later
// Use the Rust implementation unless the caller requests a native reference.
fn main() {
    println!("cargo:rustc-check-cfg=cfg(heif_sharpyuv)");
    println!("cargo:rustc-check-cfg=cfg(heif_native_sharpyuv)");
    println!("cargo:rerun-if-env-changed=HEIF_RS_DISABLED");
    println!("cargo:rerun-if-env-changed=HEIF_RS_SHARPYUV_DIR");
    println!("cargo:rerun-if-env-changed=HEIF_RS_STATIC_SHARPYUV");
    if std::env::var("HEIF_RS_DISABLED")
        .unwrap_or_default()
        .split(',')
        .any(|feature| feature == "sharpyuv")
    {
        return;
    }
    println!("cargo:rustc-cfg=heif_sharpyuv");
    if let Ok(dir) = std::env::var("HEIF_RS_SHARPYUV_DIR") {
        if !dir.is_empty() {
            let kind = if std::env::var("HEIF_RS_STATIC_SHARPYUV").as_deref() == Ok("ON") {
                "static"
            } else {
                "dylib"
            };
            println!("cargo:rustc-cfg=heif_native_sharpyuv");
            println!("cargo:rustc-link-search=native={dir}");
            println!("cargo:rustc-link-lib={kind}=sharpyuv");
        }
    }
}
