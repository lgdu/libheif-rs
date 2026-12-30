#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Assemble a plain Android library with JNI and both Prefab providers."""
import json
from pathlib import Path
import sys
from zipfile import ZIP_DEFLATED, ZipFile, ZipInfo

from elf import verify

work = Path(sys.argv[1])
version = (work / "VERSION").read_text().strip()
target = work / f"dist/libheif-rs-{version}-android.aar"
abis = {"arm64-v8a": "aarch64-linux-android", "x86_64": "x86_64-linux-android"}


# Normalize entry order, permissions and timestamps, including the nested JAR.
def put(archive, path, data):
    item = ZipInfo(path)
    item.external_attr = 0o100644 << 16
    archive.writestr(item, data, compress_type=ZIP_DEFLATED, compresslevel=6)


classes = work / "classes"
reader = "io/github/lgdu/heif/Heif.class"
with ZipFile(work / "classes.jar", "w") as jar:
    put(jar, reader, (classes / reader).read_bytes())
with ZipFile(target, "w") as aar:
    def add(path, data):
        put(aar, path, data)
    def copy(src, name):
        add(name, src.read_bytes())
    def config(path, **attrs):
        add(path, json.dumps(attrs, indent=2) + "\n")
    add("AndroidManifest.xml", """<manifest xmlns:android="http://schemas.android.com/apk/res/android"
    package="io.github.lgdu.heif">
  <uses-sdk android:minSdkVersion="24" />
</manifest>
""")
    add("proguard.txt", "-keep class io.github.lgdu.heif.Heif { *; }\n")
    add("R.txt", "")
    copy(work / "classes.jar", "classes.jar")
    config("prefab/prefab.json", name="libheif", schema_version=2, version=version, dependencies=[])
    for module, filename in (("heif", "libheif.so"), ("heif_static", "libheif_static.a")):
        prefix = "prefab/modules/" + module
        static = filename.endswith(".a")
        config(prefix + "/module.json", library_name=Path(filename).stem,
               export_libraries=["-llog", "-ldl", "-lm"] if static else [])
        for header in sorted((work / "headers/libheif").glob("*.h")):
            copy(header, f"{prefix}/include/libheif/{header.name}")
        for abi, triple in abis.items():
            folder = f"{prefix}/libs/android.{abi}"
            config(folder+"/abi.json", abi=abi, api=24, ndk=28, stl="none", static=static)
            copy(work / "build" / triple / filename, folder + "/" + filename)
    for abi, triple in abis.items():
        for name in ("libheif.so", "libheif_jni.so"):
            copy(work / "build" / triple / name, f"jni/{abi}/{name}")
    copy(work / "COMMIT", "META-INF/libheif-rs/COMMIT")
    for notice in sorted((work / "notices").rglob("*")):
        if notice.is_file():
            copy(notice, "META-INF/libheif-rs/" + notice.relative_to(work).as_posix())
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
