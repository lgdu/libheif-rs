# SPDX-License-Identifier: LGPL-3.0-or-later
"""Relink Linux C ABI probes from the measured build. Do not rebuild the codecs."""
import os
from pathlib import Path
import shlex
import subprocess

from compare import BENCH, LIB, require

PUBLIC = BENCH / "heic-public"
CXX = [os.environ.get("CXX", "c++"), "-std=c++17", "-O2", "-Wall", "-Wextra", "-Werror",
       "-I", LIB / "install/include"]
CC = os.environ.get("CC", "cc")
C11 = [CC, "-std=c11", "-O2", "-Wall", "-Wextra", "-Werror", "-I", LIB / "install/include"]
REFERENCE = LIB / "install/lib/libheif.so.1"


def symbols(path, prefix, defined=False):
    text = subprocess.check_output(["nm", "-D", "--defined-only" if defined else "-u", path],
                                   text=True)
    return {line.split()[-1].split("@")[0] for line in text.splitlines()
            if line.split() and line.split()[-1].startswith(prefix)}


def run(*cmd, **kwargs):
    subprocess.run(cmd, check=True, **kwargs)


def build(root, rust, *, plain_c=False):
    compiler, client = (C11, PUBLIC / "reference_rgb.c") if plain_c else (CXX, PUBLIC / "reference.cc")
    headers = shlex.split(subprocess.check_output(
        ["pkg-config", "--cflags", "libde265", "dav1d"], text=True))
    libs = shlex.split(subprocess.check_output(
        ["pkg-config", "--libs", "libde265", "dav1d", "aom", "x265"], text=True))
    run(*compiler, "-DHEIF_MEMORY_CHECKPOINTS", client, REFERENCE, "-o", root / "resident")
    stable = symbols(rust, "heif_", True)
    require(len(stable) == 466 and stable == symbols(REFERENCE, "heif_", True), "unexpected API")
    exports = root / "exports.map"
    exports.write_text("{ global:\n" + "".join(f"  {s};\n" for s in sorted(stable)) + "local: *; };\n")
    # Reproduce SDK-only link choices when reconstructing the timing DSO
    # from its static archive. A standard CMake build links both encoders.
    shared_flags = []
    dynamic = subprocess.check_output(["readelf", "-dW", rust], text=True)
    sections = subprocess.check_output(["readelf", "-SW", rust], text=True)
    layout = ".text.heif_still " in sections
    if layout:
        libdir = subprocess.check_output(["rustc", "--print", "target-libdir"], text=True).strip()
        lld = Path(libdir).parent / "bin/gcc-ld"
        require((lld / "ld.lld").is_file(), "missing Rust LLD for the shared SDK")
        script = BENCH.parent / "tools/release/still.ld"
        shared_flags.extend([f"-B{lld}", "-fuse-ld=lld", f"-T{script}"])
    if "BIND_NOW" in dynamic:
        shared_flags.append("-Wl,-z,now")
    if "libx265.so." not in dynamic:
        wrapper = root / "x265-runtime.o"
        entry = subprocess.check_output(
            ["bash", BENCH.parent/"tools/release/x265-runtime.sh", wrapper], text=True).strip()
        shared_flags.extend([wrapper, "-Wl,--wrap=" + entry])
    if "libaom.so." not in dynamic:
        wrapper = root / "aom-runtime.o"
        aom_wrap = subprocess.check_output(
            ["bash", BENCH.parent/"tools/release/aom-runtime.sh", wrapper], text=True).strip()
        shared_flags.extend([wrapper, "-Wl," + aom_wrap])
    if "(RELR)" in dynamic:
        shared_flags.append("-Wl,-z,pack-relative-relocs")
    for fmt, prefix, lib in (("HEIC", "de265_", "-lde265"), ("AVIF", "dav1d_", "-ldav1d")):
        folder = root / fmt
        for tag in ("original", "rust"):
            (folder / tag).mkdir(parents=True, exist_ok=True)
        basename = "lib" + fmt.lower() + "_meter.so"
        clock = folder / basename
        source = PUBLIC / (fmt.lower() + "_meter.c")
        apis = {tag: symbols(binary, prefix) for tag, binary in [("original", REFERENCE), ("rust", rust)]}
        calls = apis["rust"] | apis["original"]
        flags = [f"-Wl,--wrap={name}" for name in sorted(calls)]
        # The AV1 timer uses __real_* inside its own DSO. The HEVC timer calls
        # libde265 normally, so redirect only references in the two adapters.
        extra = ["-DHEIF_AVIF_LAYERS", "-DHEIF_DYNAMIC_CLIENT", *flags] if fmt == "AVIF" else []
        run(CC, "-std=c11", "-O2", "-Wall", "-Wextra", "-Werror", "-fPIC", "-shared",
            *headers, *extra, source, f"-Wl,-soname,{basename}", "-Wl,-z,defs", "-pthread",
            "-ldl", lib, "-o", clock)
        require(calls <= {s.removeprefix("__wrap_") for s in symbols(clock, "__wrap_"+prefix, True)},
                "incomplete probe")
        cmake = LIB / "build/libheif"
        entry = cmake / "CMakeFiles/heif.dir/link.txt"
        command = [arg for arg in shlex.split(entry.read_text()) if not arg.startswith("-Wl,--dependency-file")]
        original = folder / "original/libheif.so.1"
        command[command.index("-o")+1] = original
        run(*command, *flags, clock, cwd=cmake)
        # The same Cargo invocation produces the cdylib and PIC staticlib.
        # Use the archive to redirect native calls at link time. These two
        # instrumented DSOs are excluded from full timing and all RSS scores.
        run(CC, "-shared", "-Wl,-soname,libheif.so.1", "-Wl,-z,defs", "-Wl,--gc-sections",
            f"-Wl,--version-script={exports}", "-Wl,--whole-archive", rust.with_name("libheif.a"),
            "-Wl,--no-whole-archive", *flags, clock, *shared_flags, *libs, "-lgcc_s", "-lm", "-lpthread", "-ldl",
            "-o", folder / "rust/libheif.so.1")
        for tag, native in apis.items():
            measured = folder / tag / "libheif.so.1"
            if tag == "rust":
                linked = subprocess.check_output(["readelf", "-dW", measured], text=True)
                rebuilt = subprocess.check_output(["readelf", "-SW", measured], text=True)
                require((".text.heif_still " in rebuilt) == layout, "shared SDK layout changed")
                require(("BIND_NOW" in linked) == ("BIND_NOW" in dynamic), "binding mode changed")
                for encoder in ("libx265.so.", "libaom.so."):
                    require((encoder in dynamic) == (encoder in linked),
                            f"{encoder} linkage changed")
            require(symbols(measured, "heif_", True) == stable, "diagnostic ABI changed")
            require(not symbols(measured, prefix) and
                    symbols(measured, "__wrap_"+prefix) == {"__wrap_"+s for s in native},
                    f"{fmt} {tag} unaccounted API calls")
        run(*compiler, f"-DHEIF_{fmt}_METER", client, clock, original,
            "-o", folder / "rgb8")
