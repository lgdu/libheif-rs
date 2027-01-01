#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Exercise two Linux CMake installs through their .pc files, including the archive."""

import argparse
import csv
from hashlib import sha256
from itertools import product
import os
from pathlib import Path
import platform
import re
import shlex
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory
from types import SimpleNamespace

from public_write import SUCCESS, STRICT, check_edit, require, write

HERE = Path(__file__).resolve().parent


def environment(directory):
    env = os.environ.copy()
    env.pop("LD_PRELOAD", None)
    for key, path in (("LD_LIBRARY_PATH", directory), ("PKG_CONFIG_PATH", directory / "pkgconfig")):
        env[key] = os.pathsep.join(filter(None, (str(path), env.get(key))))
    return env


def decoder_link(app, env, decoder, static):
    linked = subprocess.check_output(["ldd", app], env=env, text=True)
    require(("libheif.so" in linked) != static and "not found" not in linked, linked)
    paths = re.findall(r"libde265\.so\.0 => (.*?) \(0x", linked)
    require(len(paths) == 1 and Path(paths[0]).samefile(decoder), f"wrong HEVC decoder for {app}")


def exercise(root, original, kit, enabled, static, decoder):
    lib = kit / "lib"
    env = environment(lib)
    package = "libheif-static" if static else "libheif"
    pc = subprocess.check_output(["pkg-config", "--variable=pcfiledir", package], env=env, text=True)
    require(Path(pc.strip()).samefile(lib / "pkgconfig"), "wrong .pc provider")
    flags = shlex.split(subprocess.check_output(["pkg-config", "--cflags", "--libs", package],
                                                env=env, text=True))
    header = kit / "include/libheif/heif_rs_tiling.h"
    require(header.exists() == enabled and (header.parent / "heif_experimental.h").exists() == enabled,
            "unexpected experimental headers")
    require((header.parent / "heif_rs_edit.h").exists() == enabled, "wrong imported edit header")
    nm = os.getenv("LLVM_NM", "llvm-nm")
    library = lib / ("libheif.a" if static else "libheif.so.1")
    flags_nm = [] if static else ["--dynamic"]
    table = subprocess.check_output([nm, *flags_nm, "--extern-only", "--defined-only", library], text=True)
    symbols = set(table.split())
    extensions = {"heif_rs_image_handle_decode_image_tile_at", "heif_rs_context_add_image_tile_at",
                  "heif_rs_context_remove_metadata"}
    require("heif_context_alloc" in symbols and symbols & extensions == (extensions if enabled else set()),
            f"unexpected exports in {library}")

    def compile_client(source):
        app = root / source.stem
        cxx = source.suffix == ".cc"
        opts = ["c++", "-std=c++17"] if cxx else ["cc", "-std=c11"]
        if source.name == "edit.c" and enabled:
            opts.extend(["-DHEIF_RS_EDIT_INSTALLED", "-I", kit / "include"])
        elif source.name == "slices.c":
            opts.extend(["-DHEIF_ENABLE_EXPERIMENTAL_FEATURES=1", "-I", header.parent])
        else:
            opts.extend(["-I", original / "include"])
        subprocess.run([*opts, "-fPIC", "-Wno-deprecated-declarations", "-Wl,--export-dynamic",
                        source, *flags, "-ldl", "-o", app],
                       check=True, env=env)
        decoder_link(app, env, decoder, static)
        return app

    def provider(app):
        return app if static else lib / "libheif.so.1"

    def call(app, reference, *args):
        library = original / "lib/libheif.so.1" if reference else provider(app)
        executable = root / "original" if reference else app
        result = subprocess.run([executable, library, *map(str, args)], cwd=root,
                                env=environment(library.parent), text=True, capture_output=True,
                                timeout=120)
        require(result.returncode == 0, f"{executable} {args}: {result.stderr[-800:]}")
        return result.stdout

    collection = compile_client(HERE.parent / "p211_collection.cc")
    if not static:
        shutil.copy2(collection, root / "original")  # Reuse this binary with libheif 1.23.7.
    decoder_link(root / "original", environment(original / "lib"), decoder, False)
    writer = compile_client(HERE / "write.c")
    edit = compile_client(HERE.parent / "p25/edit.c")
    client = SimpleNamespace(write_client=writer, installed=provider(writer))
    source = root / "source.bin"
    checks = []
    for reference, primary in product((True, False), range(2)):
        source.unlink(missing_ok=True)
        call(collection, reference, "write", source, primary)
        expected = call(collection, True, "read", source, primary)
        require(len(expected.splitlines()) == 2, "collection must contain HEIC and AVIF")
        edited = write(client, root, "installed", "brand", SUCCESS if enabled else STRICT)
        if enabled:
            check_edit(source.read_bytes(), edited)
        for file in ([source, root / "written.bin"] if enabled else [source]):
            require(call(collection, True, "read", file, primary) == expected, "upstream read")
            mode = "read-writeback" if enabled else "read"
            require(call(collection, False, mode, file, primary) == expected, "installed read")
        result = call(edit, False, "edit" if enabled else "read").split()
        require(result[0] == result[4] == "0/0" and result[1] != result[2], "installed edit")
        if enabled:
            require(call(collection, True, "read", root / "restored.bin", primary) == expected,
                    "restored primary after deleting imported XMP")
        checks.append(expected)
    tiles = 0
    if enabled:
        slices = compile_client(HERE / "slices.c")
        for codec, axes, alpha in product(("heic", "avif"), (0, 1, 2, 8), (0, 1)):
            volume = root / "volume.heif"
            volume.unlink(missing_ok=True)
            call(slices, False, codec, axes, alpha, -2)
            shutil.copyfile(volume, root / "selected.heif")
            call(slices, False, codec, axes, alpha, -1)
            tiles += (1 if axes == 0 else 2 if axes == 1 else 6) * 2
    return (platform.machine(), package, "on" if enabled else "off", len(checks),
            len(symbols & extensions), sha256("".join(checks).encode()).hexdigest(), SUCCESS if enabled else STRICT, tiles,
            sha256(decoder.read_bytes()).hexdigest())


def public_panel(root, args, decoder, *, edit=False):
    # Use one original-header client throughout. Keep the original reader's HEVC
    # dependency fixed even when switching both Rust builds to libde265-rs.
    prefix = args.original.resolve()
    operation = "edit" if edit else "write"
    sources = HERE.parent / "p25" if edit else HERE
    script = sources / f"public_{operation}.py"
    clients = [root / "read", root / operation]
    for app, source in zip(clients, (HERE.parent / "client.c", sources / f"{operation}.c"), strict=True):
        subprocess.run(["cc", "-std=c11", "-O2", "-fPIC", "-Wno-deprecated-declarations",
                        "-I", prefix / "include", source, "-L", prefix / "lib",
                        "-lheif", "-ldl", "-lcrypto", "-o", app], check=True)
    libraries = []
    for name, kit, codec in [("original", prefix, args.public_reference_decoder),
                             ("rust", args.off, decoder), ("editable", args.on, decoder)]:
        folder = root / name
        folder.mkdir()
        library = folder / "libheif.so.1"
        library.symlink_to((kit / "lib" / library.name).resolve(strict=True))
        (folder / "libde265.so.0").symlink_to(codec.resolve(strict=True))
        for client in clients:
            decoder_link(client, environment(folder), codec, False)
        libraries.extend(["--" + name, library])
    report = root / "public.csv"
    subprocess.run([sys.executable, script, "--read-client", clients[0],
                    "--client" if edit else "--write-client", clients[1], *libraries, "--output", report], check=True)
    phase = sources.name
    expected = HERE.parents[2] / "docs" / phase / f"{phase}-public-{operation}.csv"
    require(report.read_bytes() == expected.read_bytes(), f"changed public {operation} results")
    with report.open(newline="") as stream:
        files = list(csv.DictReader(stream))
    identity = (sha256(args.public_reference_decoder.read_bytes()).hexdigest(),
                sha256(decoder.read_bytes()).hexdigest(), len(files))
    if edit:
        counts = tuple(sum(r["action"] == mode for r in files) for mode in ("switch", "reselect", "read-error"))
    else:
        counts = tuple(sum(r[key] == SUCCESS for r in files) for key in ("copy", "brand"))
    return (*identity, *counts, sha256(report.read_bytes()).hexdigest())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("original", "off", "on", "output"):
        parser.add_argument("--" + name, type=Path, required=True)
    parser.add_argument("--decoder", type=Path, action="append", required=True,
                        help="path to libde265.so.0 (repeat to compare releases)")
    parser.add_argument("--public-reference-decoder", type=Path,
                        help="also run the pinned corpus with this libde265.so.0 on the reference side")
    parser.add_argument("--public-edits", action="store_true",
                        help="also compare the two P25 primary and metadata edit cycles")
    args = parser.parse_args()
    if args.public_edits and not args.public_reference_decoder:
        parser.error("--public-edits requires --public-reference-decoder")
    require(not os.environ.get("LD_PRELOAD"), "unset LD_PRELOAD before verifying installed libraries")
    rows, public, edits = [], [], []
    paths = os.environ.get("LD_LIBRARY_PATH", "")
    for decoder in args.decoder:
        require(decoder.name == "libde265.so.0" and decoder.is_file(), f"invalid library: {decoder}")
        os.environ["LD_LIBRARY_PATH"] = os.pathsep.join(filter(None, (str(decoder.absolute().parent), paths)))
        for enabled in (False, True):
            kit = args.on if enabled else args.off
            with TemporaryDirectory() as tmp:
                for static in (False, True):
                    rows.append(exercise(Path(tmp), args.original.resolve(), kit.resolve(), enabled, static, decoder))
        if args.public_reference_decoder:
            with TemporaryDirectory() as tmp:
                public.append(public_panel(Path(tmp), args, decoder))
        if args.public_edits:
            with TemporaryDirectory() as tmp:
                edits.append(public_panel(Path(tmp), args, decoder, edit=True))
    require(len({r[-1] for r in rows}) == len(args.decoder), "duplicate decoder libraries")
    require(len({r[5] for r in rows}) == 1, "decoded pixels changed across install options")
    with args.output.open("w", newline="") as f:
        out = csv.writer(f, lineterminator="\n")
        out.writerow("arch package options collections axis_symbols pixels_sha256 write_status indexed_tiles decoder_sha256".split())
        out.writerows(rows)
    for label, panel, fields in (("public", public, "copy brand public_write_sha256"),
                                  ("edits", edits, "switch reselect read_errors public_edit_sha256")):
        if not panel:
            continue
        file = args.output.with_name(args.output.stem + f"-{label}.csv")
        with file.open("w", newline="") as f:
            out = csv.writer(f, lineterminator="\n")
            out.writerow(("reference_decoder decoder_sha256 files " + fields).split())
            out.writerows(panel)


if __name__ == "__main__":
    main()
