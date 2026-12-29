#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Relink the unmodified AVIF benchmark objects for the layer-only diagnostic."""
import os
from pathlib import Path
import shlex
import subprocess
import sys

HERE = Path(__file__).resolve().parent
PUBLIC = HERE.parent / "heic-public"
sys.path.insert(0, str(PUBLIC))
from avif_meter import ENTRY, RUST, check_calls
from heic_meter import run, symbols


def build(root, bench):
    cargo = root / "cargo/release"
    work = root / "meter"
    work.mkdir(exist_ok=True)
    native = bench / "install"
    lib = work / "libheif.so.1"
    clock = work / "libavif_meter.so"
    check_calls(native / "lib/libheif.so.1", ENTRY)
    check_calls(cargo / "decode-rust", RUST)
    pkg = shlex.split(subprocess.check_output(["pkg-config", "--cflags", "--libs", "dav1d"],
                                              text=True))
    flags = [f"-Wl,--wrap=dav1d_{name}" for name in sorted(RUST)]
    run(os.getenv("CC", "cc"), "-std=gnu11", "-DHEIF_AVIF_LAYERS", "-O2",
        "-fPIC", "-Wall", "-Wextra", "-Werror", "-shared", "-Wl,-z,defs",
        "-Wl,-soname,libavif_meter.so", PUBLIC / "avif_meter.c", *flags, *pkg,
        "-pthread", "-ldl", "-o", clock)
    directory = bench / "build/libheif"
    entry = directory / "CMakeFiles/heif.dir/link.txt"
    cmd = [s for s in shlex.split(entry.read_text()) if not s.startswith("-Wl,--dependency-file")]
    cmd[cmd.index("-o") + 1] = lib
    run(*cmd, *flags, clock, cwd=directory)
    run(os.getenv("CXX", "c++"), "-std=c++17", "-O3", "-ffp-contract=off",
        "-DNDEBUG", "-pthread", "-Wall", "-Wextra", "-I", native / "include",
        HERE / "layers-self.cc", clock, lib, "-Wl,-rpath-link," + os.environ["LD_LIBRARY_PATH"],
        "-o", work / "reference-self")
    # build.sh compiles both the encoding and decoding variants. Select
    # only the archive produced without libaom, exactly as in decode-rust.
    deps = cargo / "deps"
    adapters = list(deps.glob("libheif_avif-*.rlib"))
    adapter, = [a for a in adapters if " U aom_" not in subprocess.check_output(
        ["nm", "-u", a], stderr=subprocess.DEVNULL, text=True)]
    run("rustc", "--edition=2024", "-O", HERE / "layers_self.rs",
        "-L", f"dependency={deps}", "--extern", f"heif_avif={adapter}",
        "-L", f"native={work}", "-l", "dylib=avif_meter",
        *[f"-Clink-arg={arg}" for arg in flags], "-o", work / "rust-self")
    for binary, original in ((lib, ENTRY), (work / "rust-self", RUST)):
        wrapped = symbols(binary, "__wrap_dav1d_")
        if symbols(binary, "dav1d_") or wrapped != original:
            raise ValueError(f"unwrapped or unexpected calls in {binary}: {wrapped ^ original}")
        print(binary.name, len(wrapped), "dav1d API calls covered")


if __name__ == "__main__":
    build(Path(os.environ["GAIN_WORK"]).resolve(),
          Path(os.environ["UPSTREAM"]).resolve() / "checkout/target/libheif-bench")
