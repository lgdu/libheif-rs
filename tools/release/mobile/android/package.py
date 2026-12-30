#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Assemble a plain Android library with JNI and both Prefab providers."""
import json
from pathlib import Path
import sys
from zipfile import ZIP_DEFLATED, ZipFile

from elf import verify

work = Path(sys.argv[1])
target = work / "dist/libheif-rs-0.2.0-android.aar"
abis = {"arm64-v8a": "aarch64-linux-android", "x86_64": "x86_64-linux-android"}
with ZipFile(target, "w", compression=ZIP_DEFLATED, compresslevel=6) as aar:
    def config(path, **attrs):
        aar.writestr(path, json.dumps(attrs, indent=2) + "\n")
    aar.writestr("AndroidManifest.xml", """<manifest xmlns:android="http://schemas.android.com/apk/res/android"
    package="io.github.lgdu.heif">
  <uses-sdk android:minSdkVersion="24" />
</manifest>
""")
    aar.writestr("proguard.txt", "-keep class io.github.lgdu.heif.Heif { *; }\n")
    aar.writestr("R.txt", "")
    aar.write(work / "classes.jar", "classes.jar")
    config("prefab/prefab.json", name="libheif", schema_version=2, version="0.2.0", dependencies=[])
    for module, filename in (("heif", "libheif.so"), ("heif_static", "libheif_static.a")):
        prefix = "prefab/modules/" + module
        static = filename.endswith(".a")
        config(prefix + "/module.json", library_name=Path(filename).stem,
               export_libraries=["-llog", "-ldl", "-lm"] if static else [])
        for header in (work / "headers/libheif").glob("*.h"):
            aar.write(header, f"{prefix}/include/libheif/{header.name}")
        for abi, triple in abis.items():
            folder = f"{prefix}/libs/android.{abi}"
            config(folder+"/abi.json", abi=abi, api=24, ndk=28, stl="none", static=static)
            aar.write(work / "build" / triple / filename, folder + "/" + filename)
    for abi, triple in abis.items():
        for name in ("libheif.so", "libheif_jni.so"):
            aar.write(work / "build" / triple / name, f"jni/{abi}/{name}")
    aar.write(work / "COMMIT", "META-INF/libheif-rs/COMMIT")
    for notice in (work / "notices").rglob("*"):
        if notice.is_file():
            aar.write(notice, "META-INF/libheif-rs/" + notice.relative_to(work).as_posix())
with ZipFile(target) as aar:
    if aar.testzip() or len(set(aar.namelist())) != len(aar.namelist()):
        raise ValueError("AAR integrity")
    for abi, triple in abis.items():
        for name in ("libheif.so", "libheif_jni.so"):
            verify(aar.read(f"jni/{abi}/{name}"), name, abi)
        for module, name in (("heif", "libheif.so"), ("heif_static", "libheif_static.a")):
            stored = aar.read(f"prefab/modules/{module}/libs/android.{abi}/{name}")
            if stored != (work / "build" / triple / name).read_bytes():
                raise ValueError(f"packaged {abi} {module} differs from tested SDK")
print(target, target.stat().st_size)
