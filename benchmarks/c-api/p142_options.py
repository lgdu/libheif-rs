#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare Linux CMake plans, context defaults and optional ABI with libheif 1.23.7.

Only configure CMake and compile the small public-header clients. No source
download, install or provider build. Supply previously built shared libraries.
"""
import argparse
from concurrent.futures import ThreadPoolExecutor
import csv
import os
from pathlib import Path
import re
import subprocess
import tempfile

from compare import require
from p142_experimental import exports

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
CODECS = {"LIBDE265": "libde265", "X265": "x265", "DAV1D": "dav1d", "AOM_ENCODER": "aomenc"}
SWITCHES = ("BUILD_FRAMEWORK", "WITH_GDK_PIXBUF", "WITH_REDUCED_VISIBILITY",
            "ENABLE_MULTITHREADING_SUPPORT", "ENABLE_PARALLEL_TILE_DECODING",
            "BUILD_DOCUMENTATION", "WITH_GEOTIFF", "WITH_LIBSHARPYUV", "WITH_LIBSHARPYUV_INTERNAL")
FUZZ = dict(FUZZING_C_COMPILER="/usr/bin/gcc", FUZZING_CXX_COMPILER="/usr/bin/g++",
            FUZZING_COMPILE_OPTIONS="-DHEIF_OPTION_PROBE=1", FUZZING_LINKER_OPTIONS="-Wl,--as-needed")


def vary():
    for value in ("ON", "OFF"):
        options = {k: value for k in SWITCHES}
        for codec in CODECS:
            options[f"WITH_{codec}"] = value
            options[f"WITH_{codec}_PLUGIN"] = "ON"
        yield value, dict(options, ENABLE_PLUGIN_LOADING="ON", WITH_EXAMPLES="ON", **FUZZ)
    yield "builtin", {**{f"WITH_{codec}": "ON" for codec in CODECS},
                      "ENABLE_PLUGIN_LOADING": "OFF", "ENABLE_PARALLEL_TILE_DECODING": "OFF",
                      "WITH_LIBSHARPYUV": "ON", "WITH_LIBSHARPYUV_INTERNAL": "OFF"}
    yield "fuzz", dict(WITH_FUZZERS="ON", **FUZZ)
    yield "coverage", {"ENABLE_COVERAGE": "ON"}
    yield "png", dict(WITH_EXAMPLES="ON", WITH_LIBPNG_INTERNAL="ON")
    yield "windows", dict(CMAKE_SYSTEM_NAME="Windows", CMAKE_TRY_COMPILE_TARGET_TYPE="STATIC_LIBRARY")


def configure(args, work):
    def run(job):
        label, name, options = job
        folder = work / label / name
        source = args.source if label == "upstream" else ROOT
        flags = dict(BUILD_TESTING="OFF", WITH_EXAMPLES="OFF", BUILD_DOCUMENTATION="OFF",
                     WITH_GDK_PIXBUF="OFF", CMAKE_DISABLE_FIND_PACKAGE_WEBP="ON",
                     CMAKE_INSTALL_PREFIX=folder / "prefix")
        if label == "rust":
            flags["LIBHEIF_SOURCE"] = args.source
        flags.update(options)
        command = ["cmake", "-S", source, "-B", folder, "-G", "Unix Makefiles"]
        if name == "fuzz" and label == "upstream":
            command.extend(["--trace-expand", f"--trace-source={source}/CMakeLists.txt"])
        proc = subprocess.run([*command, *(f"-D{k}={v}" for k, v in flags.items())],
                              text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=240)
        (folder / "configure.log").write_text(proc.stdout)
        (folder / "status").write_text(str(proc.returncode))
        print(label, name, proc.returncode, flush=True)

    pairs = [(label, name, options) for name, options in vary() for label in ("upstream", "rust")
             if name != "windows" or label == "rust"]
    with ThreadPoolExecutor(max_workers=2) as pool:
        list(pool.map(run, pairs))


def cmake_rows(args, work, add):
    up, rs = work / "upstream", work / "rust"
    def text(folder, path="configure.log"):
        return (folder / path).read_text()

    def unused(folder, name):
        warning = text(folder).partition("Manually-specified variables were not used by the project:")[2]
        return name in [line.strip() for line in warning.splitlines()]

    def plan(folder):
        return "\n".join(p.read_text() for p in folder.rglob("cmake_install.cmake"))

    def flags(folder):
        return text(folder, "libheif/CMakeFiles/heif.dir/flags.make")

    for base in (up, rs):
        for kind in ("ON", "OFF", "builtin"):
            require(text(base / kind, "status") == "0", (base, kind, text(base / kind)[-600:]))
    # Distinguish independent modules from native adapters. Cargo arguments
    # must be identical under either policy after replacing build paths.
    commands = []
    for kind in ("ON", "OFF"):
        folder = rs / kind
        rule = text(folder, "CMakeFiles/heif-rs.dir/build.make")
        line, = [line for line in rule.splitlines() if "cargo rustc " in line]
        commands.append(line.replace(str(folder), "<build>"))
    require(commands[0] == commands[1] and "--features bundled-plugins" in commands[0], commands)
    for codec, plugin in CODECS.items():
        key = "WITH_" + codec
        module = "libheif-" + plugin + ".so"
        for base in (up, rs):
            require(module in plan(base / "ON") and module not in plan(base / "OFF"), (base, module))
        require("plugin_info" in exports(args.installed / module), module)
        require(f"-DHAVE_{codec}=1" in flags(up / "builtin") and f"-DHAVE_{codec}=1" not in flags(up / "OFF"), key)
        require(unused(rs / "builtin", key), key)
        add(key, "module-plan+installed", "ON builtin or plugin / OFF disabled",
            f"gates {module} only / Cargo unchanged", "module-only")

    for key in (*SWITCHES, *FUZZ):
        if key != "WITH_GEOTIFF":
            require(all(unused(rs / kind, key) for kind in ("ON", "OFF")), key)
    for key in ("ENABLE_MULTITHREADING_SUPPORT", "ENABLE_PARALLEL_TILE_DECODING"):
        token = "-D" + key + "=1"
        require(token in flags(up / "ON") and token not in flags(up / "OFF"), key)
        require((token in flags(up / "builtin")) == (key == "ENABLE_MULTITHREADING_SUPPORT"), key)
        add(key, "compile-plan", "definition follows switch", "unused", "ignored")
    require("-fvisibility=hidden" in flags(up / "ON") and "-fvisibility=default" in flags(up / "OFF"),
            "C++ symbol visibility")
    add("WITH_REDUCED_VISIBILITY", "compile-plan", "hidden / default", "unused", "ignored")
    require(not unused(up / "ON", "BUILD_FRAMEWORK"), "upstream framework switch")
    add("BUILD_FRAMEWORK", "Linux only", "Apple packaging not tested", "unused on Linux", "platform-unverified")

    marker = "-DHAVE_LIBSHARPYUV=1"
    require(marker in flags(up / "ON") and marker not in flags(up / "OFF"), marker)
    require("third-party/libwebp/build/libsharpyuv.a" in text(up / "ON", "libheif/CMakeFiles/heif.dir/link.txt"),
            "bundled SharpYUV link plan")
    add("WITH_LIBSHARPYUV", "compile-plan", "sets HAVE_LIBSHARPYUV with internal library", "unused", "ignored")
    add("WITH_LIBSHARPYUV_INTERNAL", "link-plan", "references third-party/libwebp/build/libsharpyuv.a",
        "unused", "ignored")

    require("gdk-pixbuf-2.0" in text(up / "ON") and not (up / "OFF/gdk-pixbuf").exists(), "GDK detection")
    gdk = "loader planned" if "pixbufloader-heif" in plan(up / "ON") else "probe only / dependency missing"
    add("WITH_GDK_PIXBUF", "install-plan", gdk, "unused", "ignored")
    require("Doxygen" in text(up / "ON"), "Doxygen detection")
    doxygen = "doc_doxygen" if (up / "ON/Doxyfile").exists() else "probe only / Doxygen missing"
    add("BUILD_DOCUMENTATION", "configure", doxygen, "unused", "ignored")
    if text(up / "coverage", "status") == "0":
        require("-coverage" in flags(up / "coverage"), "coverage flags")
        coverage = "coverage flags"
    else:
        missing = re.search(r"Could not find (LCOV|GENHTML)", text(up / "coverage"))
        require(missing, "coverage dependency error")
        coverage = "requires " + missing[1]
    require(text(rs / "coverage", "status") == "0" and unused(rs / "coverage", "ENABLE_COVERAGE"), "coverage")
    add("ENABLE_COVERAGE", "configure", coverage, "unused", "ignored")

    # No fuzzer is built or executed. Use harmless marker flags in generated rules.
    f = up / "fuzz"
    require(text(f, "status") == "0" and text(rs / "fuzz", "status") != "0"
            and "Upstream C++ fuzz drivers are unavailable" in text(rs / "fuzz"), "fuzz switch")
    target = f / "fuzzing/CMakeFiles/api_fuzzer.dir"
    require("set(CMAKE_C_COMPILER /usr/bin/gcc " in text(f), "C compiler assignment")
    require(text(target, "link.txt").startswith("/usr/bin/g++ "), "C++ compiler assignment")
    require(FUZZ["FUZZING_COMPILE_OPTIONS"] in text(target, "flags.make")
            and FUZZ["FUZZING_LINKER_OPTIONS"] in text(target, "link.txt"), "compiler marker options")
    add("WITH_FUZZERS", "configure", "api_fuzzer target generated", "fatal error when ON", "rejected")
    for key, value in FUZZ.items():
        scope = "CMake assignment" if key == "FUZZING_C_COMPILER" else "generated rules"
        add(key, scope, value, "unused when OFF / WITH_FUZZERS=ON rejected", "ignored")

    geo = []
    for base in (up, rs):
        def active(kind):
            return "-DHAVE_GEOTIFF=1" in text(base / kind, "heifio/CMakeFiles/heifio.dir/flags.make")
        require(not active("OFF") and not unused(base / "ON", "WITH_GEOTIFF"), "GeoTIFF detection")
        if active("ON"):
            require("libgeotiff" in text(base / "ON", "examples/CMakeFiles/heif-enc.dir/link.txt"), "GeoTIFF link")
        geo.append("HAVE_GEOTIFF + link" if active("ON") else "probe only / dependency missing")
    require(geo[0] == geo[1], geo)
    add("WITH_GEOTIFF", "heifio", *geo, "same-plan")
    png = []
    for base in (up, rs):
        if text(base / "png", "status") != "0":
            require('Imported target "PNG::PNG" includes non-existent path' in text(base / "png")
                    and "third-party/libpng/build/dist/include" in text(base / "png"), "internal PNG dependency")
            png.append("missing include")
        else:
            require("third-party/libpng/build/dist/lib/libpng.a" in
                    text(base / "png", "examples/CMakeFiles/heif-enc.dir/link.txt"), "internal PNG link")
            png.append("static link planned")
    add("WITH_LIBPNG_INTERNAL", "heifio", "upstream root / " + png[0], "Rust root / " + png[1],
        "project-relative")
    require(text(rs / "windows", "status") != "0" and "native single-configuration Linux build" in
            text(rs / "windows"), "native Linux guard")


def runtime_rows(args, work, add):
    empty = work / "empty"
    plugins = work / "plugins"
    empty.mkdir()
    plugins.mkdir()
    (plugins / "libheif-svtenc.so").symlink_to(args.svt)
    stable, tiled = work / "stable-client", work / "experimental-client"
    for output, prefix in ((stable, args.prefix), (tiled, args.experimental)):
        flags = ["-DTILED", "-DHEIF_ENABLE_EXPERIMENTAL_FEATURES=1"] if output == tiled else []
        subprocess.run([os.getenv("CXX", "c++"), "-std=c++17", "-Wall", "-Wextra", "-Werror", *flags,
                        f"-I{prefix}/include", HERE / "p142_options.cc", f"-L{prefix}/lib", "-lheif", "-o", output],
                       check=True)

    def run(exe, lib, *cli, path=empty):
        env = dict(os.environ, LIBHEIF_PLUGIN_PATH=str(path), LD_BIND_NOW="1",
                   LD_LIBRARY_PATH=f"{lib.parent}:" + os.getenv("LD_LIBRARY_PATH", ""))
        env.pop("LIBHEIF_SECURITY_LIMITS", None)
        link = subprocess.check_output(["ldd", exe], env=env, text=True)
        match = re.search(r"libheif.so.1 => (\S+)", link)
        require(match and lib.samefile(match[1]), ("unexpected provider", lib))
        return subprocess.check_output([exe, *cli], cwd=work, env=env, timeout=30, text=True).splitlines()

    require(not args.rust.samefile(args.original), "identical libraries")
    pair = [args.original, args.rust]
    limits = [run(stable, lib) for lib in pair]
    require(limits[0] == limits[1] and limits[0][0] == "GGDDGGGG"
            and len(limits[0][1].split()) == 19, limits)
    add("LIBHEIF_SECURITY_LIMITS", "C ABI / 8 contexts", "off + OFF only", "off + OFF only", "same-initial-limits")
    svt = []
    for lib in pair:
        require(not run(stable, lib, "svt"), "SVT already registered")
        require(not run(stable, lib, "svt", path=f"{empty};{plugins}"), "unexpected semicolon separator on Linux")
        svt.append(run(stable, lib, "svt", path=f"{empty}:{plugins}"))
    require(svt[0] == svt[1] and "quality" in svt[0] and "chroma" not in svt[0], svt)
    add("LIBHEIF_PLUGIN_PATH", "Windows declaration", "Windows not run", "Linux colon split only / cross rejected",
        "platform-unverified")
    result = f"chroma absent from {len(svt[0])} SVT plugin parameters"
    add("chroma", "svt / parameter list", result, result, "upstream-disabled")

    symbol = "heif_context_add_tiled_image"
    experimental = args.experimental / "lib/libheif.so.1"
    require([symbol in exports(lib) for lib in (args.prefix / "lib/libheif.so.1", experimental, args.rust)]
            == [False, True, False], "experimental tiling exports")
    layout = ["128 64 64 64 2 1 0 0 0", "96 192 96 96 1 2 2 1 1", "3/0"]
    for i, expected in enumerate(layout):
        output = work / f"tile{i}.avif"
        require(run(tiled, experimental, output, str(i)) == [expected], ("tiled parameters", i))
        if i == 2:
            continue
        data = output.read_bytes()
        require(data.count(b"tilC") == 1 and data.count(b"ispe") == 1, "unique tiling boxes")
        ispe = data.index(b"ispe") + 8
        config = data.index(b"tilC") + 4
        dimensions = list(map(int, expected.split()))
        require(data[ispe:ispe + 8] == b"".join(x.to_bytes(4, "big") for x in dimensions[:2]), "ispe dimensions")
        header = (bytes([0, 0, 0, (0x15, 0x0a)[i]]) +
                  b"".join(x.to_bytes(4, "big") for x in dimensions[2:4]) + b"av01" +
                  bytes([dimensions[6]]) + b"\0\0\0\1" * dimensions[6])
        require(data[config:config + len(header)] == header, "tilC fields")
    observations = dict(version="1 accepted / tilC box version 0", image_width="128 / 96", image_height="64 / 192",
                        tile_width="64 / 96", tile_height="64 / 96", compression_format_fourcc="test replaced by av01",
                        offset_field_length="40 / 48", size_field_length="24 / 32", number_of_extra_dimensions="0 / 2",
                        extra_dimensions="1x1 accepted / 1x0 rejected 3/0", tiles_are_sequential="1 / 0")
    for key, value in observations.items():
        add(key, "experimental tiling", value, "writer export absent", "missing-ABI")


def panel(args, plans, work):
    with (ROOT / "docs/compatibility/config.csv").open() as f:
        config = list(csv.DictReader(f))
    table = {}

    def add(key, scope, upstream, rust, result):
        candidates = [r for r in config if r["条目"] == key and (
            r["类别"] == "构建配置" or r["模块"] == "heif_tiled_image_parameters"
            or r["上游位置"].split("#")[0] in {"libheif/context.cc", "libheif/plugins_windows.cc",
                                             "libheif/plugins/encoder_svt.cc"})]
        require(len(candidates) == 1 and key not in table, (key, len(candidates)))
        source = candidates[0]["上游位置"]
        table[key] = (key, source, scope, upstream, rust, result)

    cmake_rows(args, plans, add)
    runtime_rows(args, work, add)
    require(len(table) == 34, len(table))
    report = work / "p142-options.csv"
    with report.open("w", newline="") as f:
        writer = csv.writer(f, lineterminator="\n")
        writer.writerow("entry source scope upstream rust result".split())
        writer.writerows(table[k] for k in sorted(table))
    if args.check:
        require(args.check.read_bytes() == report.read_bytes(), f"changed results for {args.check}")
    else:
        args.output.write_bytes(report.read_bytes())
    print(len(table), "configuration rows checked")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ("source", "prefix", "original", "experimental", "rust", "installed", "svt"):
        parser.add_argument("--" + arg, type=lambda v: Path(v).absolute(), required=True)
    parser.add_argument("--check", type=Path, help="verify against a prior CSV instead of writing a report")
    parser.add_argument("--output", type=Path, default=ROOT / "docs/p142-options.csv")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp)
        configure(args, work)
        panel(args, work, work)


if __name__ == "__main__":
    main()
