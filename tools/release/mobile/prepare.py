#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Assemble an offline, single-runtime mobile link from the two release trees."""
import csv
from pathlib import Path
import shutil
import sys
import tomllib


def require(test, why):
    if not test:
        raise ValueError(why)


def packages(root):
    lock = tomllib.loads((root / "Cargo.lock").read_text())
    return {p["name"]: p for p in lock["package"]}


def assemble(work):
    version = (work / "VERSION").read_text().strip()
    src = work / f"libheif-rs-{version}"
    require(tomllib.loads((src / "Cargo.toml").read_text())["workspace"]["package"]["version"] == version,
            "Workspace version disagrees with SDK name")
    de = work / "libde265-rs-0.1.2"
    project = work / "wrapper"
    if "--check-lock" in sys.argv:
        expected = {**packages(src), **packages(de)}
        actual = packages(project)
        for name, meta in actual.items():
            if name == "heif-mobile":
                continue
            original = expected[name]
            # Cargo omits disabled features and dev dependencies of path dependencies.
            if "source" not in original:
                require(set(meta.pop("dependencies", ())) <= set(original.pop("dependencies", ())),
                        f"Unexpected dependencies of {name}")
            require(original == meta, f"Unexpected dependency {name}")
        require({"heif-capi", "de265-ffi", "sharpyuv-rs"} <= actual.keys(), "missing Rust provider")
        return
    for path, forms in ((de / "crates/de265-ffi/Cargo.toml", '["cdylib"]'),
                        (src / "crates/heif-capi/Cargo.toml", '["cdylib", "staticlib"]')):
        text = path.read_text()
        needle = "crate-type = " + forms
        require(text.count(needle) == 1, f"Unexpected crate types in {path}")
        path.write_text(text.replace(needle, 'crate-type = ["rlib"]'))
    (project / "Cargo.toml").write_text(f"""[workspace]
resolver = "3"
[package]
name = "heif-mobile"
version = "{version}"
edition = "2024"
license = "LGPL-3.0-or-later"
publish = false
[lib]
path = "lib.rs"
crate-type = ["staticlib"]
[dependencies]
heif-capi = {{ path = "../{src.name}/crates/heif-capi", default-features = false }}
de265-ffi = {{ path = "../libde265-rs-0.1.2/crates/de265-ffi" }}
[profile.release.package.de265-ffi]
overflow-checks = true
[profile.release.package.de265-core]
overflow-checks = true
[profile.release.package.de265-simd]
overflow-checks = true
""")
    (project / "lib.rs").write_text("extern crate heif as _;\nextern crate de265 as _;\n")
    api = work / "libheif-1.23.7/libheif/api/libheif"
    dest = work / "headers/libheif"
    for header in api.glob("*.h"):
        if header.name not in ("heif_experimental.h", "heif_emscripten.h"):
            shutil.copyfile(header, dest / header.name)
    template = (api / "heif_version.h.in").read_text()
    for key, value in zip(("MAJOR", "MINOR", "PATCH"), ("1", "23", "7")):
        template = template.replace("@PROJECT_VERSION_" + key + "@", value)
    (dest / "heif_version.h").write_text(template.replace("@PLUGIN_DIRECTORY@", ""))
    require(len(list(dest.glob("*.h"))) == 28, "Unexpected libheif headers")
    with (src / "docs/c-abi-rust.csv").open() as stream:
        exports = sorted({r["name"] for r in csv.DictReader(stream)})
    require(len(exports) == 466 and all(e.startswith("heif_") for e in exports), "C ABI")
    (work / "exports").write_text("".join(f"{e}\n" for e in exports))
    (work / "ios.exports").write_text("".join(f"_{e}\n" for e in exports))
    (work / "android.map").write_text("{ global:\n" +
        "".join(f"  {e};\n" for e in exports) + "local: *;\n};\n")


if __name__ == "__main__":
    assemble(Path(sys.argv[1]))
