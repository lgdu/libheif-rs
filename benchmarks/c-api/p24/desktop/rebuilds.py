#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare the desktop rebuilds after the SDK checks. Keep all original hashes."""

from argparse import ArgumentParser
from hashlib import sha256
from pathlib import Path
import re
import struct
import sys
from tempfile import TemporaryDirectory
from zipfile import ZipFile

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from p219_report import read, require, write
from p219_sdks import members, unpack


def digest(data):
    return sha256(data).hexdigest()


def u32(data, at):
    return struct.unpack_from("<I", data, at)[0]


def pe(data):
    """Locate the PE checksum and both COFF and IMAGE_EXPORT_DIRECTORY timestamps."""
    start = u32(data, 60)
    optional = start + 24
    require(data[start:start + 4] == b"PE\0\0" and data[optional:optional+2] == b"\x0b\x02", "PE32+")
    count = struct.unpack_from("<H", data, start + 6)[0]
    section = optional + struct.unpack_from("<H", data, start + 20)[0]
    export = u32(data, optional + 112)
    stamps = [start + 8, optional + 64]
    text = None
    require(section + count * 40 <= len(data), "short section table")
    for pos in range(section, section + 40 * count, 40):
        address, size, offset = struct.unpack_from("<III", data, pos + 12)
        require(not size or offset + size <= len(data), "short PE section")
        if address <= export and export + 8 <= address + size:
            stamps.append(offset + export - address + 4)
        if data[pos:pos + 8].rstrip(b"\0") == b".text":
            text = data[offset:offset + size]
    require(len(stamps) == 3 and text, "PE sections")
    return stamps, digest(text)


def macho(data):
    """Collect SDK and machine-code section for thin arm64 Mach-O binaries."""
    require(data[:4] == b"\xcf\xfa\xed\xfe", "Mach-O 64")
    pos = 32
    sdk = text = None
    for _ in range(u32(data, 16)):
        command, size = struct.unpack_from("<II", data, pos)
        require(size >= 8 and pos + size <= len(data), "invalid load command size")
        if command == 0x32:  # LC_BUILD_VERSION
            v = u32(data, pos + 16)
            sdk = f"{v >> 16}.{(v >> 8) & 255}.{v & 255}"
        if command == 0x19:  # LC_SEGMENT_64
            for i in range(u32(data, pos + 64)):
                part = pos + 72 + 80 * i
                if data[part:part + 16].rstrip(b"\0") == b"__text":
                    length, offset = struct.unpack_from("<QI", data, part + 40)
                    require(length and offset + length <= len(data), "short __text")
                    text = digest(data[offset:offset + length])
        pos += size
    require(text and sdk, "missing Apple build or code section")
    return sdk, text


def compare(work, folder, host, records, version):
    platform = host.split("-")[0]
    paths = {"static": "lib/libheif.a"}
    if platform == "windows":
        paths["shared"] = "bin/heif.dll"
    else:
        paths.update(shared="lib/libheif.dylib", framework="Frameworks/heif.framework/Versions/A/heif")
    file = work / f"libheif-rs-{version}-{host}-sdk.tar.gz"
    with ZipFile(folder / f"sdk-{host}.zip") as z:
        package = unpack(z, "dist/" + file.name, file)
    parts = members(file, [*paths.values(), "BUILD"])
    rows = []
    for form, path in paths.items():
        data = parts[path]
        ref, = (r for r in records if (r["platform"], r["form"]) == (platform, form))
        require((digest(data), package) == (ref["sha256"], ref["package_sha256"]), path)
        row = dict(platform=platform, form=form, bytes=len(data), sha256=digest(data),
                   compiler="", sdk="", code_sha256="", pe_metadata="", pe_remainder_sha256="")
        if platform == "macos":
            clang = re.search(rb"Apple clang version (\S+)", parts["BUILD"])
            require(clang, "missing compiler version")
            row["compiler"] = clang[1].decode()
            if form != "static":
                row["sdk"], row["code_sha256"] = macho(data)
        elif form == "shared":
            locations, row["code_sha256"] = pe(data)
            row["pe_metadata"] = " ".join(f"{p}={u32(data, p)}" for p in locations)
            rest = bytearray(data)
            for pos in locations:
                rest[pos:pos + 4] = bytes(4)
            row["pe_remainder_sha256"] = digest(rest)
        rows.append(row)
    return rows


def main():
    parser = ArgumentParser(description=__doc__)
    for option in ("reports", "control", "summary"):
        parser.add_argument("--" + option, type=Path, required=True)
    parser.add_argument("--version", default="0.3.0")
    args = parser.parse_args()
    rows = []
    with TemporaryDirectory() as tmp:
        for build, folder, name in [("first", args.reports, "sdks"), ("second", args.control, "sdk-control")]:
            records = read(args.summary / f"{name}.csv")
            for host in ("macos-arm64", "windows-x86_64-gnu"):
                for row in compare(Path(tmp), folder, host, records, args.version):
                    rows.append({"build": build, **row})
    write(args.summary, "desktop-rebuilds", rows)


if __name__ == "__main__":
    main()
