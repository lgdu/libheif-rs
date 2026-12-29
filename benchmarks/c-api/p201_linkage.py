#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Validate the installed Linux providers, including after relocation."""
import argparse
import csv
import os
import re
import shlex
import subprocess
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]


def output(*command, env=None):
    return subprocess.check_output(command, env=env, text=True).strip()


def check_symbols(library, static):
    with (ROOT / "docs/c-abi-rust.csv").open() as file:
        expected = {row["name"]: row["elf_type"] for row in csv.DictReader(file)}
    if len(expected) != 466:
        raise ValueError("Unexpected ABI baseline")
    command = ["nm", "-g", "--defined-only", library]
    if not static:
        command.insert(1, "-D")
    result = subprocess.run(command, check=True, text=True, capture_output=True)
    found = {}
    for kind, name in re.findall(r"^[0-9a-fA-F]+\s+(\w)\s+(heif_\w+)$", result.stdout, re.M):
        if static and name.startswith("heif_rs_"):
            continue  # private Rust-to-codec bridge objects in the archive
        if name in found:
            raise ValueError(f"Duplicate definition of {name} in {library}")
        found[name] = "FUNC" if kind == "T" else "OBJECT" if kind in "DBR" else kind
    if expected != found:
        raise ValueError(f"{library}: ABI difference {set(expected.items()) ^ set(found.items())}")
    print(f"{library.name}: {len(found)} stable C symbols")


def linked(binary, static, lib, decoder, env):
    entries = dict(re.findall(r"^\s*(\S+) => (.+?) \(0x[0-9a-f]+\)", output("ldd", binary, env=env), re.M))
    providers = [path for key, path in entries.items() if key.startswith("libheif.so")]
    if static and providers or not static and (len(providers) != 1 or not lib.samefile(providers[0])):
        raise ValueError(f"Unexpected libheif resolution for {binary}: {providers}")
    if decoder.exists() and not decoder.samefile(entries["libde265.so.0"]):
        raise ValueError(f"Wrong libde265 provider for {binary}")


def check(args, work):
    lib = args.prefix.resolve() / args.libdir
    decoder = args.prefix / "libde265-rs/lib/libde265.so.0"
    env = os.environ.copy()
    env["PKG_CONFIG_PATH"] = os.pathsep.join([str(lib / "pkgconfig"), env.get("PKG_CONFIG_PATH", "")])
    env["LD_LIBRARY_PATH"] = os.pathsep.join([str(lib), env.get("LD_LIBRARY_PATH", "")]).rstrip(":")
    inputs = [("libde265", args.source / "examples/example.heic"),
              ("dav1d", args.source / "tests/data/clap_cropped_irot_imir.avif")]
    clients = []
    project = ["cmake_minimum_required(VERSION 3.21)", "project(check CXX)",
               "find_package(libheif 1.23.7 EXACT CONFIG REQUIRED NO_DEFAULT_PATH PATHS \"${SDK}\")"]
    for static in (False, True):
        kind = "static" if static else "shared"
        file = lib / ("libheif.a" if static else "libheif.so.1")
        if args.mode not in (kind, "both"):
            if file.exists():
                raise ValueError(f"Unexpected {file}")
            continue
        check_symbols(file, static)
        module = "libheif-static" if static else "libheif"
        flags = shlex.split(output("pkg-config", "--cflags", "--libs", module, env=env))
        if static and "-DLIBHEIF_STATIC_BUILD" not in flags:
            raise ValueError("Missing static build definition")
        c_client = work / f"c-{kind}"
        subprocess.run(["cc", "-std=c11", HERE / "p171_select.c", *flags, "-o", c_client], check=True)
        clients.append((c_client, static))
        name = f"cpp-{kind}"
        target = "libheif::heif_static" if static and args.mode == "both" else "libheif::heif"
        project += [f'add_executable({name} "${{CLIENT}}")',
                    f"target_compile_features({name} PRIVATE cxx_std_17)",
                    f"target_link_libraries({name} PRIVATE {target})"]
        if static:
            project.append(f"target_compile_definitions({name} PRIVATE EXPECT_STATIC)")
        if args.sharp is not None:
            project.append(f"target_compile_definitions({name} PRIVATE EXPECT_SHARP={int(args.sharp)})")
        clients.append((work / "build" / name, static))
    (work / "CMakeLists.txt").write_text("\n".join(project) + "\n")
    subprocess.run(["cmake", "-S", work, "-B", work / "build", f"-DSDK={lib}/cmake/libheif",
                    f"-DCLIENT={HERE}/p201_linkage.cc"], check=True)
    subprocess.run(["cmake", "--build", work / "build"], check=True)
    results = {}
    for binary, static in clients:
        linked(binary, static, lib / "libheif.so.1", decoder, env)
        results[binary.name] = [output(binary, codec, path, env=env) for codec, path in inputs]
    if len(set(map(tuple, results.values()))) != 1:
        raise ValueError(results)
    print(f"{len(results)} clients agree: {next(iter(results.values()))}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, default=ROOT / "target/libheif-bench/libheif-1.23.7")
    parser.add_argument("--prefix", required=True, type=Path)
    parser.add_argument("--libdir", default="lib")
    parser.add_argument("--mode", choices=("static", "shared", "both"), default="both")
    parser.add_argument("--sharp", action=argparse.BooleanOptionalAction)
    with tempfile.TemporaryDirectory(prefix="heif linkage ") as tmp:
        check(parser.parse_args(), Path(tmp))
