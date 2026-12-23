#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Relink the verified libheif 1.23.7 objects into separate timing and heap builds."""

import json
import os
from pathlib import Path
import re
import shlex
import subprocess

HERE = Path(__file__).resolve().parent
CXX = os.environ.get("CXX", "c++")
SHARED = ["-shared", "-Wl,-z,defs", "-Wl,-rpath,$ORIGIN"]
RELEASE = ["-O3", "-DNDEBUG", "-std=c++17"]
WRAPPED = {
    "malloc", "calloc", "free", "_Znwm", "_Znam", "_ZnwmRKSt9nothrow_t",
    "_ZnamRKSt9nothrow_t", "_ZdlPv", "_ZdaPv", "_ZdlPvm", "_ZdaPvm",
}
# Native entry points in the four pinned files. Never wrap the whole plugin:
# formatting packets and copying planes in that code belong to libheif.
CALLS = {
    "encoder_x265.cc": r"x265_api_get|x265_cleanup|(?:encoder->)?api->\w+",
    "encoder_aom.cc": r"aom_(?:codec|img)_\w+",
    "decoder_libde265.cc": r"de265_\w+",
    "decoder_dav1d.cc": (r"dav1d_(?:default_settings|open|close|data_create|data_unref|"
                        r"picture_unref|send_data|get_picture)"),
}


def symbols(path):
    output = subprocess.check_output(["nm", "-D", "-u", path], text=True)
    return {line.split()[-1].split("@")[0] for line in output.splitlines() if line.strip()}


def timed_object(entry, command, source):
    # The macro preserves C API macros and indirect x265 calls, including
    # multiline argument lists. Compile a private copy with the original flags.
    body = source.read_text()
    calls = rf"\b({CALLS[source.name]})\("
    body, count = re.subn(calls, r"HEIF_BENCH_NATIVE(\1, ", body)
    if not count:
        raise RuntimeError(f"no codec calls in {source.name}")
    if source.name == "encoder_aom.cc":
        # libaom's release function is passed to unique_ptr as a deleter.
        if body.count("aom_img_free);") != 1:
            raise RuntimeError("unexpected libaom input deleter")
        body = body.replace("aom_img_free);",
                            "+[](aom_image_t* p) { HEIF_BENCH_NATIVE(aom_img_free, p); });")
    copy = Path("timed", source.name).resolve()
    copy.write_text('#include "meter.h"\n' + body)
    output = copy.with_suffix(".o")
    command[command.index("-o") + 1] = str(output)
    command[command.index(entry["file"])] = str(copy)
    subprocess.run([*command, "-iquote", HERE, "-iquote", source.parent],
                   cwd=entry["directory"], check=True)
    return output


def build():
    Path("timed").mkdir(exist_ok=True)
    objects, timed, found = [], [], set()
    for entry in json.loads(Path("build/compile_commands.json").read_text()):
        command = shlex.split(entry["command"])
        obj = Path(entry["directory"]) / command[command.index("-o") + 1]
        if "heif.dir" not in obj.parts:
            continue
        source = Path(entry["file"])
        objects.append(obj)
        if source.name in CALLS:
            timed.append(timed_object(entry, command, source))
            found.add(source.name)
        else:
            timed.append(obj)
    if found != CALLS.keys():
        raise RuntimeError("missing pinned libheif plugin objects")

    libs = shlex.split(subprocess.check_output(
        ["pkg-config", "--libs", "x265", "libde265", "aom", "dav1d"], text=True))
    subprocess.run([CXX, *RELEASE, "-fPIC", *SHARED, HERE / "meter.cc",
                    "-o", "libheif-meter.so"], check=True)
    base = symbols("install/lib/libheif.so")
    heap_api = re.compile(r"_Z(?:nw|na|dl|da).*|malloc|calloc|realloc|free|aligned_alloc|"
                          r"posix_memalign|memalign|strdup|strndup|mmap|munmap")
    missing = {name for name in base if heap_api.fullmatch(name)} - WRAPPED
    if missing:
        raise RuntimeError(f"untracked allocation calls: {sorted(missing)}")

    wrappers = [f"-Wl,--wrap={name}" for name in sorted(WRAPPED)]
    subprocess.run([CXX, "-std=c++17", "-O0", "-fno-builtin", HERE / "test_meter.cc",
                    *wrappers, "-L.", "-lheif-meter", "-Wl,-rpath,$ORIGIN",
                    "-o", "test-meter"], check=True)
    subprocess.run(["./test-meter"], check=True)
    for mode, inputs in (("time", timed), ("heap", objects)):
        lib = f"libheif-{mode}.so"
        wrap = wrappers if mode == "heap" else []
        subprocess.run([CXX, *SHARED, *wrap, *inputs, "-L.", "-lheif-meter",
                        *libs, "-pthread", "-o", lib], check=True)
        imports = symbols(lib)
        for api in ("x265_api_get_", "de265_decode", "aom_codec_encode", "dav1d_get_picture"):
            if not any(name.startswith(api) for name in imports):
                raise RuntimeError(f"expected shared codec library for {api}")
        if mode == "heap" and imports & WRAPPED:
            raise RuntimeError("incomplete libheif allocation instrumentation")
        subprocess.run([CXX, *RELEASE, "-DHEIF_CORE_METER", "-Wall", "-Wextra",
                        HERE / "worker.cc", "-Iinstall/include", "-Ilibheif-1.23.7/libheif",
                        "-L.", f"-lheif-{mode}", "-lheif-meter", "-Wl,-rpath,$ORIGIN",
                        *shlex.split(subprocess.check_output(
                            ["pkg-config", "--cflags", "--libs", "dav1d"], text=True)),
                        "-o", f"core-{mode}-worker"], check=True)
        subprocess.run([CXX, *RELEASE, "-Wall", "-Wextra", HERE / "index.cc",
                        "-Iinstall/include", "-L.", f"-lheif-{mode}", "-lheif-meter",
                        "-Wl,-rpath,$ORIGIN", "-o", f"index-{mode}-worker"], check=True)


if __name__ == "__main__":
    build()
