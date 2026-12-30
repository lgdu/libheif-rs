#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Match both tested SDKs to the pinned core, public headers and build inputs."""
import hashlib
import io
import json
from pathlib import Path
import plistlib
import shutil
import sys
from zipfile import ZipFile

def version(work):
    # Earlier v0.2.0 work folders predate VERSION.
    stamp = work / "VERSION"
    return stamp.read_text().strip() if stamp.is_file() else "0.2.0"


def check(ok, reason):
    if not ok:
        raise ValueError(reason)


def check_zip(archive, work, platform, form):
    commit = (work / "COMMIT").read_bytes().strip()
    sdk_version = version(work)
    check(archive.name.startswith(f"libheif-rs-{sdk_version}-"), "Wrong package version")
    headers = {p.name: p.read_bytes() for p in (work / "headers/libheif").glob("*.h")}
    check(len(headers) == 28, "Missing reference headers")
    with ZipFile(archive) as z:
        paths = z.namelist()
        check(not z.testzip() and len(paths) == len(set(paths)), "Corrupt ZIP")
        check(all(not Path(n).is_absolute() and ".." not in Path(n).parts for n in paths), "Unsafe path")
        check(not any(n.lower().endswith((".heic", ".avif", ".apk", ".jpg")) for n in paths),
              "Test input in SDK")

        def api(folder):
            actual = {n[len(folder):]: z.read(n) for n in paths if n.startswith(folder) and n.endswith(".h")}
            check(actual == headers, "SDK headers differ from checked upstream headers")

        if platform == "android":
            check(json.loads(z.read("prefab/prefab.json"))["version"] == sdk_version,
                  "Wrong Android Prefab version")
            base = "META-INF/libheif-rs/"
            notices = base + "notices/"
            check(b'android:minSdkVersion="24"' in z.read("AndroidManifest.xml"), "Android platform")
            with ZipFile(io.BytesIO(z.read("classes.jar"))) as jar:
                check(b"([B)Landroid/graphics/Bitmap;" in jar.read("io/github/lgdu/heif/Heif.class"),
                      "Missing Java reader")
            for module, name in (("heif", "libheif.so"), ("heif_static", "libheif_static.a")):
                folder = f"prefab/modules/{module}/"
                api(folder + "include/libheif/")
                for arch in ("arm64-v8a", "x86_64"):
                    path = folder + "libs/android." + arch + "/"
                    metadata = json.loads(z.read(path + "abi.json"))
                    static = name.endswith(".a")
                    check(metadata == dict(abi=arch, api=24, stl="none", ndk=28, static=static),
                          "Android Prefab ABI")
                    lib = z.read(path + name)
                    if static:
                        check(lib.startswith(b"!<arch>\n"), "Android archive")
                    else:
                        check(lib == z.read(f"jni/{arch}/{name}") and lib.startswith(b"\x7fELF"),
                              "Prefab and JNI providers differ")
                        check(b"Java_io_github_lgdu_heif_Heif_decode\0" in z.read(f"jni/{arch}/libheif_jni.so"),
                              "JNI provider")
        else:
            base = "libheif.xcframework/"
            notices = base + "Notices/"
            slices = plistlib.loads(z.read(base + "Info.plist"))["AvailableLibraries"]
            check(len(slices) == 2 and {s["LibraryIdentifier"] for s in slices}
                  == {"ios-arm64", "ios-arm64_x86_64-simulator"}, "XCFramework slices")
            for part in slices:
                folder = base + part["LibraryIdentifier"] + "/"
                simulator = part.get("SupportedPlatformVariant") == "simulator"
                architectures = ["arm64", "x86_64"] if simulator else ["arm64"]
                check(part["SupportedPlatform"] == "ios" and sorted(part["SupportedArchitectures"]) == architectures
                      and simulator == part["LibraryIdentifier"].endswith("-simulator"), "iOS architectures")
                if form == "dynamic":
                    check(part["LibraryPath"] == "libheif.framework", "Dynamic framework path")
                    folder += "libheif.framework/"
                    api(folder + "Headers/")
                    plist = plistlib.loads(z.read(folder + "Info.plist"))
                    check(plist["CFBundleShortVersionString"] == sdk_version, "Wrong framework version")
                    check(plist["MinimumOSVersion"] == "14.0" and plist["CFBundleExecutable"] == "libheif",
                          "Deployment version")
                    check(z.getinfo(folder + "libheif").file_size > 0 and
                          b"module libheif" in z.read(folder + "Modules/module.modulemap"), "Framework module")
                else:
                    check(part["LibraryPath"] == "libheif.a" and z.getinfo(folder+"libheif.a").file_size > 0,
                          "Static library path")
                    prefix = folder + part["HeadersPath"] + "/"
                    api(prefix + "libheif/")
                    check(b"module libheif" in z.read(prefix + "module.modulemap"), "Static module")
        check(z.read(base + "COMMIT").strip() == commit, "Wrong libheif-rs revision")
        for path in (work / "notices").rglob("*"):
            if path.is_file():
                name = path.relative_to(work / "notices").as_posix()
                check(z.read(notices + name) == path.read_bytes(), "Wrong license file " + name)


def stage(work, packages, out):
    sdk = "libheif-rs-" + version(work)
    out.mkdir(exist_ok=False)
    for platform, forms in (("android", {"aar": sdk + "-android.aar"}),
                            ("ios", {k: f"{sdk}-ios-{k}.xcframework.zip" for k in ("dynamic", "static")})):
        folder = packages / platform
        manifest = "SHA256SUMS-" + platform
        check({p.name for p in folder.iterdir()} == {*forms.values(), manifest}, "Unexpected files")
        expected = (folder / manifest).read_text().splitlines()
        check(len(expected) == len(forms), "Invalid manifest")
        for form, name in forms.items():
            src = folder / name
            check(not src.is_symlink() and src.is_file(), "Invalid SDK")
            digest = hashlib.sha256(src.read_bytes()).hexdigest()
            check(f"{digest}  {name}" in expected, "Wrong archive digest")
            check_zip(src, work, platform, form)
            shutil.copyfile(src, out / name)
            print(name, digest, src.stat().st_size)


if __name__ == "__main__":
    if len(sys.argv) != 4:
        sys.exit("Usage: stage-mobile.py MOBILE_WORK PACKAGES OUTPUT")
    stage(*(Path(p).resolve() for p in sys.argv[1:]))
