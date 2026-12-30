#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check Android architecture, page alignment and dynamic dependencies."""
from pathlib import Path
from struct import unpack_from
import sys


def verify(data, name, abi):
    machine = {"arm64-v8a": 183, "x86_64": 62}[abi]
    if data[:6] != b"\x7fELF\x02\x01" or unpack_from("<HH", data, 16) != (3, machine):
        raise ValueError(f"Wrong shared object format for {abi} {name}")
    start, = unpack_from("<Q", data, 32)
    size, count = unpack_from("<HH", data, 54)
    segments, dynamic = [], []
    for i in range(count):
        kind, flags, offset, vaddr, _, filesz, _, align = unpack_from("<II6Q", data, start+i*size)
        if kind == 1:
            if align < 16384 or (offset-vaddr) % 16384 or flags & 3 == 3:
                raise ValueError(f"Invalid Android load segment in {name}")
            segments.append((offset, vaddr, filesz))
        if kind == 2:
            dynamic = [unpack_from("<QQ", data, pos) for pos in range(offset, offset+filesz, 16)]
    addr, = [value for tag, value in dynamic if tag == 5]
    table, = [offset+addr-base for offset, base, length in segments if base <= addr < base+length]
    def text(at):
        return data[at:data.index(b"\0", at)].decode("ascii")
    deps = {text(table+val) for key, val in dynamic if key == 1}
    soname, = [text(table+val) for key, val in dynamic if key == 14]
    expected = {"libc.so", "libdl.so", "liblog.so", "libm.so"}
    if name == "libheif_jni.so":
        expected |= {"libheif.so", "libjnigraphics.so"}
        if not {"libheif.so", "libjnigraphics.so"} <= deps:
            raise ValueError("Invalid JNI dependencies")
    if not deps or deps-expected or soname != name or any(tag in (15, 29) for tag, _ in dynamic):
        raise ValueError(f"Unexpected Android linkage {soname} {deps}")
    print(abi, name, "16 KiB aligned", sorted(deps))


if __name__ == "__main__":
    for library in ("libheif.so", "libheif_jni.so"):
        verify((Path(sys.argv[1])/library).read_bytes(), library, sys.argv[2])
