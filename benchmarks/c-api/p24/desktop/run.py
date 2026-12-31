# SPDX-License-Identifier: LGPL-3.0-or-later
"""Exercise the installed C ABI from native C compilers, including MSVC.

The tally covers actual evaluated expressions in successfully completed
clients. It never counts export lookups, addresses or library-internal calls.
"""
import argparse
import csv
from hashlib import sha256
import os
import shutil
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory

HERE = Path(__file__).resolve().parent
C = HERE.parents[1]
ROOT = C.parents[1]
WIN = sys.platform == "win32"
APPLE = sys.platform == "darwin"
EXE = ".exe" if WIN else ""
CLIENTS = ("annotations", "author", "brands", "components", "derived", "display",
           "encoders", "metadata", "plugins", "profiles", "relations", "sequence", "writable", "lifetime")


def need(ok, *context):
    if not ok:
        raise ValueError(context)


def interface(folder):
    with (ROOT / "docs/c-abi-rust.csv").open() as src:
        api = list(csv.DictReader(src))
    symbols = [r["name"] for r in api if r["elf_type"] == "FUNC"]
    objects = [r["name"] for r in api if r["elf_type"] == "OBJECT"]
    need(len(symbols) == len(set(symbols)) == 465 and objects == ["heif_error_success"])
    # Every test program has a single caller thread. No asynchronous
    # library callback writes the log. Abort/timeout discards the result.
    lines = [
        "#define _GNU_SOURCE", "#define HEIF_NATIVE_TRACE 1",
        "#include <stdio.h>", "#include <stdlib.h>", "#include <libheif/heif.h>",
        *(f'#include <libheif/{h}>' for h in sorted({r["header"] for r in api} | {"heif_plugin.h"})),
        f"static unsigned p24_calls[{len(symbols)}];",
        r"""
static void p24_save(void) {
    FILE *logfile = fopen("calls.txt", "w");
    if (!logfile) abort();
    for (unsigned i = 0; i < sizeof(p24_calls)/sizeof(p24_calls[0]); ++i)
        if (p24_calls[i] && fprintf(logfile, "%u %u\n", i, p24_calls[i]) < 0) abort();
    if (fclose(logfile)) abort();
}
static void p24_call(unsigned i) {
    static int started;
    if (!started) {
        if (atexit(p24_save)) abort();
        started = 1;
    }
    ++p24_calls[i];
}
""",
    ]
    for i, name in enumerate(symbols):
        lines.append(f"#define {name}(...) (p24_call({i}), {name}(__VA_ARGS__))")
    (folder / "trace.h").write_text("\n".join(lines) + "\n")
    return symbols


def build(folder, lib, includes, symbols, msvc):
    cc = "cl" if msvc else os.getenv("CC", "gcc" if WIN else "cc")
    plug = folder / "extensions"
    plug.mkdir()
    plugin = plug / ("fixture.dll" if WIN else "fixture.so")
    base = [cc, "/nologo", "/std:c17", "/MD", "/O2", "/wd4996", f"/I{includes}"] if msvc else [
        cc, "-std=c11", "-O2", "-Wno-deprecated-declarations", f"-I{includes}"]
    if msvc:
        (folder / "abi.def").write_text(
            f"LIBRARY {lib.name}\nEXPORTS\n" + "\n".join(symbols) + "\nheif_error_success DATA\n")
        subprocess.run(["lib", "/nologo", "/MACHINE:X64", "/DEF:abi.def", "/OUT:abi.lib"],
                       cwd=folder, check=True)
    if APPLE:
        base += ["-Wl,-rpath," + str(lib.parent)]
    for name in (*CLIENTS, "plugin_fixture"):
        source = (HERE if name == "lifetime" else C) / (name + ".c")
        module = name == "plugin_fixture"
        out = plugin if module else name + EXE
        if msvc:
            mode = ["/LD"] if module else [f"/FI{folder / 'trace.h'}"]
            args = [*mode, source, "abi.lib", f"/Fe:{out}"]
        else:
            mode = ["-shared", "-fPIC"] if module else ["-include", "trace.h"]
            args = [*mode, source, lib, "-o", out]
            if not (APPLE or WIN):
                args += ["-ldl", "-lm"]
        subprocess.run(base + args, check=True, cwd=folder)
    return plugin


def suite(call, data, plugin, work):
    sys.path.insert(0, str(C))
    from relation_cases import fixture
    from extended import add_group
    call("brands")
    call("encoders")
    call("writable")
    call("components", "test")
    call("components", "write", "color.heif", 0)
    call("components", "read", "color.heif")
    for case in ("note", "ref", "camera", "tag"):
        call("annotations", "write", "note.avif", 4, case)
        call("annotations", "read", "note.avif", 4, case)
    call("annotations", "write", "group.avif", 4, "camera")
    add_group(work / "group.avif")
    call("annotations", "read", "group.avif", 4, "group")
    for codec, fmt in [("heic", 1), ("avif", 4)]:
        for case in ("inverse-z", "grid"):
            (work / "aux.heif").write_bytes(fixture(codec, case))
            output = call("relations", "aux.heif")
            need(b"read," not in output, codec, case)
            if case == "inverse-z":
                need(b"thumbnails,2 " in output and output.count(b"info=1") == 2, output)
        for case in ("mixed", "uri", "compressed", "assigned", "group"):
            call("author", codec, case, case + "." + codec)
            call("metadata", case + "." + codec)
        call("display", codec, "late", "hdr." + codec)
        call("profiles", "hdr." + codec)
        for case in ("overlay", "grid", "steps"):
            call("derived", codec, case, case + "." + codec)
        call("sequence", "write", "seq." + codec, fmt)
        call("sequence", "read", "seq." + codec, 8)
        call("metadata", data / ("clap_cropped_irot_imir.avif" if fmt == 4 else "clap_cropped.heic"))
    call("plugins", "note.avif")
    call("plugins", plugin, plugin.parent)
    call("lifetime", data / "clap_cropped.avif", data / "clap_cropped.heic")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("include", type=Path)
    parser.add_argument("lib", type=Path)
    parser.add_argument("reference", type=Path)
    parser.add_argument("source", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("tag")
    parser.add_argument("--msvc", action="store_true")
    a = parser.parse_args()
    a.out.mkdir(exist_ok=True, parents=True)
    data = a.source.resolve() / "tests/data"
    lib = a.lib.resolve(strict=True)
    with TemporaryDirectory() as directory:
        work = Path(directory).resolve()
        symbols = interface(work)
        plugin = build(work, lib, a.include.resolve(), symbols, a.msvc)
        # Load a byte-for-byte copy under the import name of the Rust library.
        dll = "heif.dll" if WIN else "libheif.dylib" if APPLE else "libheif.so.1"
        providers = []
        for side, path in (("upstream", a.reference), ("rust", lib)):
            target = work / side / dll
            target.parent.mkdir()
            shutil.copyfile(path, target)
            need(target.read_bytes() == path.read_bytes(), target)
            providers.append(target)
        seen = [{name: {} for name in symbols} for _ in providers]
        empty = work / "empty"
        empty.mkdir()
        env = dict(os.environ, LIBHEIF_PLUGIN_PATH=str(empty), HEIF_TEST_INTRA="1")
        key = "PATH" if WIN else "DYLD_LIBRARY_PATH" if APPLE else "LD_LIBRARY_PATH"
        base = env.get(key, "")
        if a.msvc:
            # Use cl/link from vcvars64 for the build, then load precisely the
            # UCRT64 dependencies used for both libraries. Hosted Windows PATH
            # also includes incompatible copies of the same DLLs.
            base = os.environ["P24_UCRT_BIN"] + os.pathsep + base
        results = []
        log = work / "calls.txt"

        def invoke(index, name, *args):
            provider = providers[index]
            env[key] = str(provider.parent) + os.pathsep + base
            log.unlink(missing_ok=True)
            proc = subprocess.run([work / (name + EXE), provider, *map(str, args)], timeout=120, cwd=work,
                                  env=env, capture_output=True)
            if a.msvc and proc.returncode in (0xC0000135, 0xC0000139):
                for target in (provider, work / (name + EXE)):
                    subprocess.run(["dumpbin", "/nologo", "/dependents", target], check=True)
            need(not proc.returncode, provider.parent.name, name, args[:3], proc.returncode,
                 proc.stdout[-512:], proc.stderr[-1000:])
            lines = log.read_text().splitlines()
            need(lines, name)
            for row in lines:
                i, count = map(int, row.split())
                record = seen[index][symbols[i]]
                record[name] = record.get(name, 0) + count
            frames = "-"
            if name == "sequence" and args[0] == "read":
                pixels = (work / "planes.bin").read_bytes()
                need(len(pixels) and proc.stdout.count(b"frame ") >= 3, "sequence output")
                frames = sha256(pixels).hexdigest()
            output = proc.stdout.replace(b"\r\n", b"\n")
            return output, frames, len(lines)

        def call(name, *args):
            writing = name in {"author", "derived", "display"} or (
                name in {"annotations", "components", "sequence"} and args[0] == "write")
            before, pixels, count = invoke(writer, name, *args)
            check = "write"
            if not writing:
                after, other, _ = invoke(1 - writer, name, *args)
                need(pixels == other, name, args, pixels, other)
                # The first line of lifetime describes the provider's own
                # encoded file. Lines 2 and 3 use the same external inputs.
                first, second = (v.splitlines()[1:] if name == "lifetime" else v.splitlines()
                                 for v in (before, after))
                need(first == second, name, args, first[:2], second[:2])
                check = "same"
            results.append((a.tag, len(results), providers[writer].parent.name, name, count, check, pixels))
            return before

        for writer in (0, 1):
            suite(call, data, plugin, work)
        missing = [s for s in symbols if not all(calls[s] for calls in seen)]
        print(a.tag, "direct", len(symbols) - len(missing), "cases", len(results))
        need(not missing, missing)
        with (a.out / f"p24-direct-{a.tag}.csv").open("w", newline="") as f:
            writer = csv.writer(f, lineterminator="\n")
            writer.writerow("target symbol clients upstream_calls rust_calls".split())
            for s in symbols:
                clients = set(seen[0][s]) & set(seen[1][s])
                need(clients, s)
                writer.writerow((a.tag, s, " ".join(sorted(clients)),
                                 sum(seen[0][s].values()), sum(seen[1][s].values())))
        with (a.out / f"p24-sessions-{a.tag}.csv").open("w", newline="") as f:
            writer = csv.writer(f, lineterminator="\n")
            writer.writerow("target index writer client functions check pixels_sha256".split())
            writer.writerows(results)


if __name__ == "__main__":
    main()
