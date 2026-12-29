// SPDX-License-Identifier: LGPL-3.0-or-later
// Use the same opt-in switch as CMake and heif-capi. Leave portable and
// cross builds independent of native libraries by default.
fn main() {
    println!("cargo:rustc-check-cfg=cfg(heif_sharpyuv)");
    println!("cargo:rerun-if-env-changed=HEIF_RS_SHARPYUV_DIR");
    println!("cargo:rerun-if-env-changed=HEIF_RS_STATIC_SHARPYUV");
    if let Ok(dir) = std::env::var("HEIF_RS_SHARPYUV_DIR") {
        if !dir.is_empty() {
            let kind = if std::env::var("HEIF_RS_STATIC_SHARPYUV").as_deref() == Ok("ON") {
                "static"
            } else {
                "dylib"
            };
            println!("cargo:rustc-cfg=heif_sharpyuv");
            println!("cargo:rustc-link-search=native={dir}");
            println!("cargo:rustc-link-lib={kind}=sharpyuv");
        }
    }
}
