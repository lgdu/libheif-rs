#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Build diagnostics from the same C++ objects and Rust rlib as the HEIC score."""
import argparse
import os
from pathlib import Path
import shlex
import subprocess

HERE = Path(__file__).resolve().parent


def symbols(path, prefix="de265_", defined=False):
    output = subprocess.check_output(["nm", "-D", "--defined-only" if defined else "-u", path], text=True)
    return {s.split()[-1].split("@")[0].removeprefix(prefix)
            for s in output.splitlines() if s.split() and s.split()[-1].startswith(prefix)}


def run(*cmd, **opts):
    subprocess.run(cmd, check=True, **opts)


def build(native, cmake, cargo, work, headers, *, apple=False):
    work.mkdir(exist_ok=True, parents=True)
    clock = work / "libheic_meter.so"
    lib = work / "libheif.so.1"
    run(os.getenv("CC", "cc"), "-std=c11", "-Wall", "-Wextra", "-Werror", "-fPIC", "-O2",
        "-shared", "-Wl,-soname,libheic_meter.so", "-Wl,-z,defs",
        "-I", native / "include", HERE / "heic_meter.c", "-L", native / "lib", "-lde265",
        "-pthread", "-ldl", "-o", clock)
    covered = symbols(clock, "__wrap_de265_", True)
    source = HERE.parent / "heic-hdr" if apple else HERE
    reference = symbols((headers.parent if apple else native) / "lib/libheif.so.1")
    rust = symbols(cargo / ("release/rust" if apple else "release/heic-public"))
    if not reference or not rust or (reference | rust) - covered:
        raise ValueError(f"unexpected HEVC surface: {(reference | rust) - covered}")
    flags = [f"-Wl,--wrap=de265_{name}" for name in sorted(covered)]
    entry = cmake / "libheif/CMakeFiles/heif.dir/link.txt"
    command = [arg for arg in shlex.split(entry.read_text()) if not arg.startswith("-Wl,--dependency-file")]
    command[command.index("-o") + 1] = lib
    run(*command, *flags, clock, cwd=cmake / "libheif")
    options = ["-O3", "-ffp-contract=off", "-DNDEBUG", "-pthread"] if apple else ["-O2"]
    run(os.getenv("CXX", "c++"), "-std=c++17", *options, "-DHEIF_HEIC_METER",
        "-I", headers, source / "reference.cc", clock, lib, f"-Wl,-rpath-link,{native}/lib",
        "-o", work / "reference-self")
    deps = cargo / "release/deps"
    adapter, = deps.glob("libheif_heic-*.rlib")
    link = [*flags, f"-L{native}/lib", "-lde265"]
    run("rustc", "--edition=2024", "--cfg", "heic", "-O", source / ("layers.rs" if apple else "rgb_self.rs"),
        "-L", f"dependency={deps}", "-L", f"native={native}/lib", "--extern", f"adapter={adapter}",
        "-L", f"native={work}", "-l", "dylib=heic_meter",
        *[f"-Clink-arg={s}" for s in link], "-o", work / "rust-self")
    for binary, original in ((lib, reference), (work / "rust-self", rust)):
        measured = symbols(binary, "__wrap_de265_")
        if symbols(binary) or not measured <= original or "decode" not in measured:
            raise ValueError(f"{binary} unwrapped or unexpected HEVC calls")
        print(binary.name, len(measured), "libde265 API calls covered")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("native", "cmake", "cargo", "work"):
        parser.add_argument(name, type=Path)
    parser.add_argument("--headers", type=Path)
    parser.add_argument("--apple", action="store_true", help="separate RGB8 and Apple Y8 layers")
    a = parser.parse_args()
    build(a.native.resolve(), a.cmake.resolve(), a.cargo.resolve(), a.work.resolve(),
          (a.headers or a.native / "include").resolve(), apple=a.apple)
