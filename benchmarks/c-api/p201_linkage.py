#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Validate installed shared and static C providers, including after relocation."""
import argparse
from collections import Counter
import csv
import os
import re
import shlex
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
APPLE = sys.platform == "darwin"
WINDOWS = sys.platform == "win32"


def output(*command, env=None):
    return subprocess.check_output(command, env=env, text=True).strip()


def symbols(library, static, *, sections=False):
    if APPLE:
        # A Rust staticlib includes the toolchain's standard library. Xcode's
        # nm may not understand the embedded LLVM bitcode in these members.
        # Use the Rust toolchain's matching reader when available.
        tool = Path(output("rustc", "--print", "target-libdir")).parent / "bin/llvm-nm"
        if tool.is_file():
            fmt = "darwin" if sections else "bsd"
            command = [tool, "--extern-only", "--defined-only", "--format=" + fmt, library]
        else:
            command = ["nm", "-gmU" if sections else "-gU", library]
    else:
        command = ["nm", "-g", "--defined-only", library]
        if not static and not WINDOWS:
            command.insert(1, "-D")
    result = subprocess.run(command, text=True, capture_output=True)
    if result.returncode:
        raise RuntimeError(f"{command[0]} failed on {library}: {result.stderr[:2000]}")
    return result.stdout


def check_imports(library, expected):
    # An import archive and a staticlib both end in .a. Check the MinGW
    # address slots, including the data export, and only allow call thunks
    # for functions. A client that uses just a few APIs cannot catch gaps.
    required = Counter(("I", "__imp_" + name) for name in expected)
    required.update(("T", name) for name, kind in expected.items() if kind == "FUNC")
    actual = Counter(re.findall(r"^[0-9a-fA-F]+\s+(\w)\s+((?:__imp_)?heif_\w+)$",
                                symbols(library, True), re.M))
    # The archive has a linker-generated DLL name record, not a C API.
    actual.pop(("I", "heif_dll_iname"), None)
    if actual != required:
        missing = list((required - actual).elements())[:5]
        extra = list((actual - required).elements())[:5]
        raise ValueError(f"{library}: import mismatch, missing {missing}, unexpected {extra}")
    print(f"{library.name}: {len(expected)} import slots and {required.total() - len(expected)} thunks")


PLUGIN_DATA = frozenset({"heif_error_ok", "heif_error_unsupported_parameter", "heif_error_invalid_parameter_value"})


def check_symbols(library, static, *, archive_plugin_data=False):
    with (ROOT / "docs/c-abi-rust.csv").open() as file:
        expected = {row["name"]: row["elf_type"] for row in csv.DictReader(file)}
    if len(expected) != 466:
        raise ValueError("Unexpected ABI baseline")
    if static and archive_plugin_data:
        expected.update(dict.fromkeys(PLUGIN_DATA, "OBJECT"))
    definitions = symbols(library, static)
    found = {}
    for kind, name in re.findall(r"^[0-9a-fA-F]+\s+(\w)\s+_?(heif_\w+)$", definitions, re.M):
        if (static or WINDOWS) and name.startswith("heif_rs_"):
            continue  # private Rust-to-codec bridge objects in the archive
        if name in found:
            raise ValueError(f"Duplicate definition of {name} in {library}")
        # Darwin nm reports a constant with a relocated pointer in the
        # Mach-O __const section as S. Only this one C data symbol is valid.
        if APPLE and name == "heif_error_success" and kind == "S":
            sections = symbols(library, static, sections=True)
            if not re.search(r"\(__[A-Z_]+,__const\).*\s_heif_error_success$", sections, re.M):
                raise ValueError(f"Unexpected heif_error_success section in {library}")
            kind = "R"
        if name in PLUGIN_DATA and kind != "D":
            raise ValueError(f"Expected initialized writable object {name} in {library}")
        found[name] = "FUNC" if kind == "T" else "OBJECT" if kind in "DBR" else kind
    if expected != found:
        raise ValueError(f"{library}: ABI difference {set(expected.items()) ^ set(found.items())}")
    if WINDOWS and not static:
        # nm can include non-exported definitions on PE. Inspect the actual
        # DLL export directory as well as the definition type in each object.
        pe = output("objdump", "-p", library)
        public = set(re.findall(r"^\s*\[\s*\d+\].*?\b(heif_\w+)$", pe, re.M))
        if public != set(expected):
            raise ValueError(f"{library}: DLL exports differ: {public ^ set(expected)}")
    print(f"{library.name}: 466 stable C symbols, {len(found) - 466} plugin objects")
    return expected


def linked(binary, static, lib, decoder, env, *, data_only=False):
    if APPLE or WINDOWS:
        if APPLE:
            depend = output("otool", "-L", binary)
            shared = "libheif.dylib" in depend or "heif.framework/" in depend
        else:
            depend = output("objdump", "-p", binary)
            shared = bool(re.search(r"DLL Name:\s*(?:lib)?heif\.dll\b", depend, re.I))
        if static == shared:
            raise ValueError(f"Unexpected shared dependency for {binary}: {shared}")
        return
    entries = dict(re.findall(r"^\s*(\S+) => (.+?) \(0x[0-9a-f]+\)", output("ldd", binary, env=env), re.M))
    providers = [path for key, path in entries.items() if key.startswith("libheif.so")]
    if static and providers or not static and (len(providers) != 1 or not lib.samefile(providers[0])):
        raise ValueError(f"Unexpected libheif resolution for {binary}: {providers}")
    # A client referencing only the three data symbols may drop every
    # codec under --as-needed. If it resolves one, its provider must match.
    if data_only and "libde265.so.0" not in entries:
        return
    if decoder.exists() and ("libde265.so.0" not in entries or not decoder.samefile(entries["libde265.so.0"])):
        raise ValueError(f"Wrong libde265 provider for {binary}")


def check(args, work):
    lib = args.prefix.resolve() / args.libdir
    # A producer's pkg-config directories can be reachable in a relocated
    # smoke test on that same machine. Also inspect the shipped metadata.
    config = lib / "cmake/libheif/libheif-config.cmake"
    for meta in (config, *sorted((lib / "pkgconfig").glob("libheif*.pc"))):
        if re.search(r'(?:\s-L|INTERFACE_LINK_DIRECTORIES\s+")(?:/|[A-Za-z]:[/\\])',
                     meta.read_text(encoding="utf-8")):
            raise ValueError(f"Build-machine link directory in {meta}")
    decoder = args.prefix / "libde265-rs/lib/libde265.so.0"
    env = os.environ.copy()
    env["PKG_CONFIG_PATH"] = os.pathsep.join([str(lib / "pkgconfig"), env.get("PKG_CONFIG_PATH", "")])
    search = "PATH" if WINDOWS else "DYLD_LIBRARY_PATH" if APPLE else "LD_LIBRARY_PATH"
    directory = args.prefix.resolve() / "bin" if WINDOWS else lib
    env[search] = os.pathsep.join([str(directory), env.get(search, "")]).rstrip(os.pathsep)
    shared = directory / ("heif.dll" if WINDOWS else "libheif.dylib" if APPLE else "libheif.so.1")
    if WINDOWS and args.mode == "static" and (lib / "libheif.dll.a").exists():
        raise ValueError("Unexpected import archive in a static-only install")
    suffix = ".exe" if WINDOWS else ""
    inputs = [("libde265", args.source / "examples/example.heic"),
              ("dav1d", args.source / "tests/data/clap_cropped_irot_imir.avif")]
    clients, prefixes = [], []
    project = ["cmake_minimum_required(VERSION 3.21)", "project(check CXX)",
               "find_package(libheif 1.23.7 EXACT CONFIG REQUIRED NO_DEFAULT_PATH PATHS \"${SDK}\")"]
    for static in (False, True):
        kind = "static" if static else "shared"
        file = lib / "libheif.a" if static else shared
        if args.mode not in (kind, "both"):
            if file.exists():
                raise ValueError(f"Unexpected {file}")
            continue
        expected = check_symbols(file, static, archive_plugin_data=args.archive_plugin_data)
        if WINDOWS and not static:
            check_imports(lib / "libheif.dll.a", expected)
        module = "libheif-static" if static else "libheif"
        flags = shlex.split(output("pkg-config", "--cflags", "--libs", module, env=env))
        if static and "-DLIBHEIF_STATIC_BUILD" not in flags:
            raise ValueError("Missing static build definition")
        if static and args.mode == "static":
            default = shlex.split(output("pkg-config", "--cflags", "--libs", "libheif", env=env))
            if flags != default:
                raise ValueError("Default package differs from the only installed provider")
        if not static:
            # A shared-only consumer should not need any codec .pc files.
            isolated = dict(env, PKG_CONFIG_PATH="", PKG_CONFIG_LIBDIR=str(lib / "pkgconfig"))
            if flags != shlex.split(output("pkg-config", "--cflags", "--libs", module, env=isolated)):
                raise ValueError("Shared C flags depend on external codec metadata")
        c_client = work / f"c-{kind}{suffix}"
        subprocess.run(["cc", "-std=c11", HERE / "p171_select.c", *flags, "-o", c_client], check=True)
        clients.append((c_client, static))
        if static and args.archive_plugin_data:
            obj = work / f"plugin-data{suffix}"
            subprocess.run(["cc", "-std=c11", HERE / "p25/headers.c", *flags, "-o", obj], check=True)
            linked(obj, True, shared, decoder, env, data_only=True)
            if output(obj, env=env) != "0/0,5/2005,5/2006":
                raise ValueError("Unexpected plugin error data")
        old = work / f"legacy-{kind}{suffix}"
        subprocess.run(["cc", "-std=c11", HERE / "p217_prefix.c", *flags, "-o", old], check=True)
        prefixes.append((old, static))
        name = f"cpp-{kind}"
        target = "libheif::heif_static" if static and args.mode == "both" else "libheif::heif"
        project += [f'add_executable({name} "${{CLIENT}}")',
                    f"target_compile_features({name} PRIVATE cxx_std_17)",
                    f"target_link_libraries({name} PRIVATE {target})"]
        if static:
            project.append(f"target_compile_definitions({name} PRIVATE EXPECT_STATIC)")
        if args.sharp is not None:
            project.append(f"target_compile_definitions({name} PRIVATE EXPECT_SHARP={int(args.sharp)})")
        clients.append((work / "build" / (name + suffix), static))
    (work / "CMakeLists.txt").write_text("\n".join(project) + "\n")
    subprocess.run(["cmake", "-S", work, "-B", work / "build", f"-DSDK={lib.as_posix()}/cmake/libheif",
                    f"-DCLIENT={HERE.as_posix()}/p201_linkage.cc"], check=True)
    subprocess.run(["cmake", "--build", work / "build"], check=True)
    results = {}
    for binary, static in clients:
        linked(binary, static, shared, decoder, env)
        results[binary.name] = [output(binary, codec, path, env=env) for codec, path in inputs]
    if len(set(map(tuple, results.values()))) != 1:
        raise ValueError(results)
    print(f"{len(results)} clients agree: {next(iter(results.values()))}")
    legacy = {}
    for binary, static in prefixes:
        linked(binary, static, shared, decoder, env)
        legacy[binary.name] = tuple(output(binary, codec, path, env=env) for codec, path in inputs)
    if len(set(legacy.values())) != 1 or any(len(row.splitlines()) != 13 for row in next(iter(legacy.values()))):
        raise ValueError(f"v1 to v4 decoding clients disagree {legacy}")
    print(f"{len(prefixes)} library forms passed 26 legacy option checks each")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, default=ROOT / "target/libheif-bench/libheif-1.23.7")
    parser.add_argument("--prefix", required=True, type=Path)
    parser.add_argument("--libdir", default="lib")
    parser.add_argument("--mode", choices=("static", "shared", "both"), default="both")
    parser.add_argument("--archive-plugin-data", action="store_true",
                        help="also require the three writable heif_plugin.h objects in libheif.a")
    parser.add_argument("--sharp", action=argparse.BooleanOptionalAction)
    with tempfile.TemporaryDirectory(prefix="heif linkage ") as tmp:
        check(parser.parse_args(), Path(tmp))
