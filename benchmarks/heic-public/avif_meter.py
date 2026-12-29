#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Link dedicated self-time workers from the ordinary benchmark objects."""
import argparse
import os
from pathlib import Path
import shlex
import subprocess

HERE = Path(__file__).resolve().parent
ENTRY = {"default_settings", "open", "close", "data_create", "data_unref",
         "picture_unref", "send_data", "get_picture"}
RUST = ENTRY | {"parse_sequence_header", "data_wrap"}


def check_calls(path, required):
    table = subprocess.check_output(["nm", "-D", "-u", path], text=True)
    actual = {s.split()[-1][6:].split("@")[0] for s in table.splitlines()
              if s.split() and s.split()[-1].startswith("dav1d_")}
    if actual != required:
        raise ValueError(f"changed dav1d surface in {path}: {actual ^ required}")


def build(native, cmake, cargo, work, headers):
    check_calls(native / "lib/libheif.so.1", ENTRY)
    check_calls(cargo / "release/avif-rgb", RUST)
    work.mkdir(exist_ok=True, parents=True)
    obj = work / "meter.o"
    subprocess.run([os.getenv("CC", "cc"), "-std=gnu11", "-O2", "-Wall", "-Wextra", "-Werror",
                    "-fPIC", "-I", native / "include", "-c", HERE / "avif_meter.c", "-o", obj],
                   check=True)
    flags = [f"-Wl,--wrap=dav1d_{sym}" for sym in sorted(RUST)]
    # Relink, never modify the installation or any dav1d binary. The linker
    # redirects only references from the adapter objects, not internal calls.
    lib = work / "libheif.so.1"
    entry = cmake / "libheif/CMakeFiles/heif.dir/link.txt"
    command = [arg for arg in shlex.split(entry.read_text()) if not arg.startswith("-Wl,--dependency-file")]
    pos = command.index("-o")
    command[pos + 1] = lib
    subprocess.run([*command[:pos], *flags, obj, *command[pos:]], check=True, cwd=cmake / "libheif")
    subprocess.run([os.getenv("CXX", "c++"), "-std=c++17", "-O2", "-DHEIF_AVIF_METER",
                    "-I", headers, HERE / "reference.cc", lib, f"-Wl,-rpath-link,{native}/lib",
                    "-o", work / "reference-self"], check=True)
    deps = cargo / "release/deps"
    adapter, = deps.glob("libheif_avif-*.rlib")
    link = [str(obj), *flags, f"-L{native}/lib", "-ldav1d"]
    subprocess.run(["rustc", "--edition=2024", "-O", HERE / "avif_self.rs",
                    "-L", f"dependency={deps}", "-L", f"native={native}/lib",
                    "--extern", f"heif_avif={adapter}", *[f"-Clink-arg={arg}" for arg in link],
                    "-o", work / "rust-self"], check=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("native", "cmake", "cargo", "work"):
        parser.add_argument(name, type=Path)
    parser.add_argument("--headers", type=Path)
    a = parser.parse_args()
    build(a.native.resolve(), a.cmake.resolve(), a.cargo.resolve(), a.work.resolve(),
          a.headers or a.native / "include")
