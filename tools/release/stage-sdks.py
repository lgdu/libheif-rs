#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check four release SDKs without loading binaries or unpacking artifact paths."""
import argparse
import hashlib
from pathlib import Path
import re
import shutil
import tarfile

DECODER = "libde265-rs-0.1.2-source.tar.gz"
DECODER_SHA = "a41c473ed8d1bc76129a64f41fc9068251f5974214fe7a77a97cf99e0cc0bd4c"
COMMON = {
    "lib/libheif.a", "lib/pkgconfig/libheif.pc", "lib/pkgconfig/libheif-static.pc",
    "lib/cmake/libheif/libheif-config.cmake", "include/libheif/heif.h",
    "LICENSE", "COPYING", "COPYING.libheif", "README.md", "COMMIT", "SHA256SUMS",
    *("rust-dependencies/sharpyuv-rs-0.1.0/" + n for n in ("LICENSE", "NOTICE", "PATENTS")),
}
NATIVE = {
    "macos-arm64": {"lib/libheif.dylib", "Frameworks/heif.framework/Versions/A/heif"},
    "windows-x86_64-gnu": {"bin/heif.dll", "lib/libheif.dll.a"},
}


def verify(archive, revision, build, files):
    """Compare every regular file to the bundled manifest, including both providers."""
    root = archive.name.removesuffix(".tar.gz")
    if archive.is_symlink() or not archive.is_file():
        raise ValueError(f"Expected regular archive {archive}")
    actual, metadata, seen, links = {}, {}, set(), {}
    required = COMMON | files
    with tarfile.open(archive, "r|gz") as tar:
        for entry in tar:
            name = Path(entry.name).relative_to(root)
            if name in seen or ".." in name.parts:
                raise ValueError(f"Invalid path {entry.name}")
            seen.add(name)
            if entry.isdir():
                continue
            if entry.issym():
                target = Path(entry.linkname)
                if target.is_absolute() or ".." in target.parts:
                    raise ValueError(f"Unexpected symlink {entry.name}")
                links[name.as_posix()] = entry.linkname
                continue
            if not entry.isfile():
                raise ValueError(f"Unexpected archive member {entry.name}")
            key = name.as_posix()
            if key in required and not entry.size:
                raise ValueError(f"Empty {key}")
            with tar.extractfile(entry) as f:
                if key in ("COMMIT", "BUILD", "BUILD.txt", "SHA256SUMS", DECODER):
                    data = metadata[key] = f.read()
                    if key != "SHA256SUMS":
                        actual[key] = hashlib.sha256(data).hexdigest()
                else:
                    actual[key] = hashlib.file_digest(f, "sha256").hexdigest()

    missing = required - actual.keys() - metadata.keys()
    if missing:
        raise ValueError(f"{archive}: missing {sorted(missing)}")
    if metadata["COMMIT"].decode().strip() != revision:
        raise ValueError(f"{archive}: commit mismatch")
    build_file = "BUILD.txt" if DECODER in files else "BUILD"
    if build not in metadata.get(build_file, b"").decode().splitlines():
        raise ValueError(f"{archive}: platform or version mismatch")
    expected = {}
    for line in metadata["SHA256SUMS"].decode().splitlines():
        digest, path = line.split(maxsplit=1)
        path = path.removeprefix("*").removeprefix("./")
        if path in expected:
            raise ValueError(f"{archive}: duplicate manifest entry {path}")
        expected[path] = digest
    if expected != actual:
        raise ValueError(f"{archive}: checksum mismatch")
    if DECODER in files:
        if actual[DECODER] != DECODER_SHA:
            raise ValueError(f"{archive}: unexpected HEVC decoder source")
        if (links.get("lib/libheif.so") != "libheif.so.1" or
                links.get("libde265-rs/lib/libde265.so") != "libde265.so.0"):
            raise ValueError(f"{archive}: missing Linux linker symlinks")
    print(f"{archive.name}: {len(actual)} files verified")
    return metadata.get(DECODER)


def stage(packages, dist, version, revision):
    if not re.fullmatch(r"\d+\.\d+\.\d+", version) or not re.fullmatch(r"[0-9a-f]{40}", revision):
        raise ValueError("Expected release version and full Git commit")
    prefix = f"libheif-rs-{version}"
    archives = []
    for arch in ("x86_64", "aarch64"):
        file = packages / "linux" / f"sdk-{arch}" / f"{prefix}-linux-{arch}-gnu-sdk.tar.gz"
        decoder = verify(file, revision, f"libheif-rs {version} Linux {arch} GNU",
                         {"lib/libheif.so.1", "libde265-rs/lib/libde265.so.0", "verify-sdk.sh", DECODER})
        archives.append(file)
    for platform, files in NATIVE.items():
        file = packages / "native" / f"sdk-{platform}" / "dist" / f"{prefix}-{platform}-sdk.tar.gz"
        verify(file, revision, f"libheif-rs {version} {platform}", files)
        archives.append(file)
    dist.mkdir(exist_ok=True)
    (dist / DECODER).write_bytes(decoder)
    for file in archives:
        shutil.copyfile(file, dist / file.name)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("packages", type=Path)
    parser.add_argument("dist", type=Path)
    parser.add_argument("version")
    parser.add_argument("revision")
    stage(**vars(parser.parse_args()))
