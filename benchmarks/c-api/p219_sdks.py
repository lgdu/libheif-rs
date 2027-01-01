#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Inspect downloaded desktop/mobile artifacts with LLVM without executing the binaries."""

import argparse
from hashlib import sha256
from pathlib import Path
import re
import runpy
import struct
import subprocess
import tarfile
import tempfile
from zipfile import ZipFile

from p201_linkage import PLUGIN_DATA
from p219_report import ARCHES, DOCS, digest, read, require, write

RELEASE = DOCS.parent / "tools/release"
DESKTOP = runpy.run_path(str(RELEASE / "stage-sdks.py"))
MOBILE = runpy.run_path(str(RELEASE / "stage-mobile.py"))
ELF = runpy.run_path(str(RELEASE / "mobile/android/elf.py"))
APPLE_CPU = {0x0100000C: "arm64", 0x01000007: "x86_64"}


def tool(name, *args):
    result = subprocess.run(
        ["llvm-" + name, *args], capture_output=True, text=True, timeout=90, check=False
    )
    # llvm-nm may see archive members without any public symbols. Surface
    # the actual reader error if a later object cannot be inspected.
    for line in result.stderr.splitlines():
        if line and not (name == "nm" and line.endswith(": no symbols")):
            raise ValueError(f"llvm-{name}: {line}")
    result.check_returncode()
    return result.stdout


def symbol_table(nm):
    # Static archives also contain private Rust-to-codec bridge objects.
    symbols = {}
    for kind, name in re.findall(r"^[0-9a-fA-F]+\s+(\w)\s+_?(heif_\w+)$", nm, re.M):
        if name.startswith("heif_rs_"):
            continue
        require(name not in symbols, f"duplicate definition of {name}")
        if name == "heif_error_success" and kind in "RDBS":
            kind = "OBJECT"
        symbols[name] = "FUNC" if kind == "T" else kind
    return symbols


def needed_codecs(nm):
    # A static archive may import a function that is provided by a different
    # object in that same archive. Only expose unresolved codec families.
    undefined = set(re.findall(r"^\s+U (\S+)$", nm, re.M))
    defined = set(re.findall(r"^[0-9a-fA-F]+\s+\w\s+(\S+)$", nm, re.M))
    return sorted(
        {
            m[1]
            for name in undefined - defined
            if (m := re.match(r"(?:__imp_)?_?(de265|aom|dav1d|x265)_", name))
        }
    )


def inspect(work, platform, arch, form, data, revision, package, *, archive_plugin_data=False):
    static = form == "static"
    apple = platform in {"macos", "ios", "ios-sim"}
    pe = platform == "windows"
    mobile = platform in {"android", "ios", "ios-sim"}
    file = work / "member"
    file.write_bytes(data)
    require(not static or data.startswith(b"!<arch>\n"), f"{platform} archive")
    headers = tool("readobj", "--file-headers", file)
    targets = {t.replace("arm64", "aarch64") for t in re.findall(r"^Arch: (\S+)", headers, re.M)}
    require(
        targets == {arch.replace("arm64", "aarch64")}, f"unexpected {platform} architecture {targets}"
    )
    flags = [] if static or pe or apple else ["--dynamic"]
    nm = tool("nm", "-g", *flags, file)
    names = symbol_table(nm)
    expected = {r["name"]: r["elf_type"] for r in read(DOCS / "c-abi-rust.csv")}
    require(len(expected) == 466, "stable ABI baseline")
    if static and archive_plugin_data:
        require(not mobile, "mobile SDKs use the stable ABI only")
        expected.update(dict.fromkeys(PLUGIN_DATA, "D"))
    require(
        names == expected,
        f"{platform} {arch} {form} definition mismatch {list(names.items() ^ expected.items())[:8]}",
    )
    if static:
        deps = needed_codecs(nm)
        if mobile:
            require(not deps, f"unresolved mobile codec symbols {deps}")
    else:
        if pe:
            exports = re.findall(r"^  Name: (heif_\w+)$", tool("readobj", "--coff-exports", file), re.M)
            deps = re.findall(r"^  Name: (\S+)$", tool("readobj", "--coff-imports", file), re.M)
        elif apple:
            exports = re.findall(
                r"\b_(heif_\w+)$", tool("objdump", "--macho", "--exports-trie", file), re.M
            )
            dylibs = tool("objdump", "--macho", "--dylibs-used", file).splitlines()[1:]
            deps = [s.split(" (compatibility")[0].strip() for s in dylibs if s.strip()]
            for dep in deps:
                # The macOS SDK deliberately links the four Homebrew opt
                # symlinks documented in native.md. No Cellar or build paths.
                brew = re.fullmatch(
                    r"/opt/homebrew/opt/(libde265|x265|dav1d|aom)/lib/lib[\w.]+\.dylib", dep
                )
                require(
                    dep.startswith(("@rpath/", "/usr/lib/", "/System/Library/"))
                    or (platform == "macos" and brew),
                    "unexpected Mach-O dependency " + dep,
                )

        else:
            exports = re.findall(r"^[0-9a-fA-F]+\s+\w\s+(heif_\w+)$", nm, re.M)
            info = tool("readobj", "--needed-libs", file)
            deps = info.split("NeededLibraries [")[1].split("]")[0].split()
        require(len(exports) == len(expected) and set(exports) == set(expected), f"{platform} exports")
        require(deps, f"{platform} missing dependencies")
        deps = sorted({Path(n).name for n in deps if re.search(r"(aom|dav1d|de265|x265)", n)})
        if mobile:
            require(not deps, f"external mobile codec dependency {deps}")
    return dict(
        platform=platform,
        arch=arch,
        form=form,
        functions=465,
        objects=len(expected) - 465,
        link_codecs=" ".join(deps) or "none",
        on_demand="none",
        bytes=len(data),
        sha256=sha256(data).hexdigest(),
        package_sha256=package,
        commit=revision,
    )


def members(archive, expected):
    base = archive.name.removesuffix(".tar.gz") + "/"
    result = {}
    with tarfile.open(archive, "r|gz") as tar:
        for entry in tar:
            key = entry.name.removeprefix(base)
            if entry.isfile() and key in expected:
                require(entry.size < 256 << 20 and key not in result, "wrong member size or duplicate")
                result[key] = tar.extractfile(entry).read()
    require(result.keys() == set(expected), "missing package members")
    return result


def unpack(outer, inner, path):
    require(
        outer.namelist().count(inner) == 1 and outer.getinfo(inner).file_size < 256 << 20,
        "missing, repeated or oversized SDK",
    )
    path.write_bytes(outer.read(inner))
    return digest(path)


def encoder_sonames(manifest, binary):
    """ELF DT_NEEDED excludes the two encoding libraries opened on first use."""
    names = re.findall(
        rb"^(HEVC|AV1) encoding: (lib(?:x265|aom)\.so\.[0-9]+) \(on demand in libheif\.so\.1\)$",
        manifest,
        re.MULTILINE,
    )
    require(len(names) == 2 and len(dict(names)) == 2, "missing or repeated Linux encoder")
    for codec, name in names:
        prefix = b"libx265." if codec == b"HEVC" else b"libaom."
        require(name.startswith(prefix) and name + b"\0" in binary, "wrong on-demand codec or ABI")
    return " ".join(sorted(name.decode("ascii") for _, name in names))


def desktop(work, archive, platform, arch, revision, version, *, archive_plugin_data=False):
    linux = platform == "linux"
    name = (
        f"linux-{arch}-gnu"
        if linux
        else "windows-x86_64-gnu"
        if platform == "windows"
        else "macos-arm64"
    )
    sdk = work / f"libheif-rs-{version}-{name}-sdk.tar.gz"
    with ZipFile(archive) as z:
        sha = unpack(z, sdk.name if linux else "dist/" + sdk.name, sdk)
        if not linux:
            require(
                z.read("dist/SHA256SUMS").decode().strip().split()
                in ([sha, sdk.name], [sha, "*" + sdk.name]),
                "desktop manifest",
            )
            for mode in ("0", "1"):
                require(
                    z.read(f"apps/plugins-{mode}.csv").decode().strip() == f"{mode},16,8,32,32,64",
                    "native plugin lifecycle",
                )
    static = "lib/libheif.a"
    if linux:
        decoder = "libde265-rs/lib/libde265.so.0"
        lib = "lib/libheif.so.1"
        DESKTOP["verify"](
            sdk,
            revision,
            f"libheif-rs {version} Linux {arch} GNU",
            {lib, decoder, "verify-sdk.sh", DESKTOP["DECODER"]},
        )
        data = members(sdk, [lib, static, decoder, "BUILD.txt"])
        folder = archive.parent / ("sdk-linkage-" + arch)
        (link,) = read(folder / "sdk-linkage.csv")
        require(link["arch"] == arch and link["commit"] == revision, "linkage revision")
        for key, part in [("shared", lib), ("static", static), ("decoder", decoder)]:
            require(
                sha256(data[part]).hexdigest() == link[key + "_sha256"], "consumer used a different SDK"
            )
        for key, part in [
            ("public", "rust"),
            ("wide", "c-heic-wide"),
            ("frames", "c-sequences-public"),
            ("static_sequences", "c-static-sequences"),
        ]:
            require(digest(folder / (part + ".csv")) == link[key + "_sha256"], "transcript mismatch")
        require(
            len(read(folder / "c-read.csv")) == 357
            and len(read(folder / "c-heic-wide.csv")) == 87
            and len(read(folder / "c-sequences-public.csv")) == 119,
            "incomplete SDK replay",
        )
    else:
        DESKTOP["verify"](sdk, revision, f"libheif-rs {version} {name}", DESKTOP["NATIVE"][name])
        lib = "bin/heif.dll" if platform == "windows" else "lib/libheif.dylib"
        forms = [lib, static]
        if platform == "macos":
            forms.append("Frameworks/heif.framework/Versions/A/heif")
        data = members(sdk, forms)
    for kind, part in [("shared", lib), ("static", static)]:
        row = inspect(work, platform, arch, kind, data[part], revision, sha,
                      archive_plugin_data=archive_plugin_data)
        if linux and kind == "shared":
            row["on_demand"] = encoder_sonames(data["BUILD.txt"], data[part])
        yield row
    if platform == "macos":
        yield inspect(work, platform, arch, "framework", data[forms[2]], revision, sha)


def apple_slices(data):
    # Universal binaries contain either archive or Mach-O slices. Check
    # the slice metadata here and the actual CPU of every file in LLVM.
    magic, count = struct.unpack_from(">II", data)
    require(magic in {0xCAFEBABE, 0xCAFEBABF} and count == 2, "simulator universal binary")
    fmt = ">IIIII" if magic == 0xCAFEBABE else ">IIQQII"
    size = struct.calcsize(fmt)
    spans = []
    result = {}
    for i in range(count):
        cpu, _, off, length, align = struct.unpack_from(fmt, data, 8 + size * i)[:5]
        require(cpu in APPLE_CPU and APPLE_CPU[cpu] not in result, "duplicate or unknown CPU")
        require(
            align <= 31
            and off % (1 << align) == 0
            and 8 + size * count <= off < off + length <= len(data),
            "invalid slice",
        )
        spans.append((off, off + length))
        result[APPLE_CPU[cpu]] = data[off : off + length]
    spans.sort()
    require(spans[0][1] <= spans[1][0], "overlapping slices")
    return result


def mobile(work, archive, platform, prepared):
    basename = "libheif-rs-" + MOBILE["version"](prepared)
    revision = (prepared / "COMMIT").read_text().strip()
    require(
        re.fullmatch("[0-9a-f]{40}", revision)
        and (prepared / "notices/inputs.sha256").read_bytes()
        == (RELEASE / "mobile/inputs.sha256").read_bytes(),
        "prepare mobile notices and headers from the checked-out source",
    )
    forms = (
        {"aar": f"{basename}-android.aar"}
        if platform == "android"
        else {kind: f"{basename}-ios-{kind}.xcframework.zip" for kind in ("dynamic", "static")}
    )
    with ZipFile(archive) as z:
        manifest = z.read("SHA256SUMS-" + platform).decode().splitlines()
        require(len(manifest) == len(forms), "invalid mobile checksums")
        for kind, name in forms.items():
            file = work / name
            sha = unpack(z, name, file)
            require(sha + "  " + name in manifest, "mobile package checksum")
            MOBILE["check_zip"](file, prepared, platform, kind)
            with ZipFile(file) as sdk:
                if platform == "android":
                    for abi, arch in [("arm64-v8a", "aarch64"), ("x86_64", "x86_64")]:
                        for lib in ("libheif.so", "libheif_jni.so"):
                            ELF["verify"](sdk.read(f"jni/{abi}/{lib}"), lib, abi)
                        for module, form, lib in [
                            ("heif", "shared", "libheif.so"),
                            ("heif_static", "static", "libheif_static.a"),
                        ]:
                            data = sdk.read(f"prefab/modules/{module}/libs/android.{abi}/{lib}")
                            yield inspect(work, platform, arch, form, data, revision, sha)
                else:
                    form = "shared" if kind == "dynamic" else "static"
                    basename = "libheif.framework/libheif" if kind == "dynamic" else "libheif.a"
                    for target, subdir in [
                        ("ios", "ios-arm64"),
                        ("ios-sim", "ios-arm64_x86_64-simulator"),
                    ]:
                        data = sdk.read(f"libheif.xcframework/{subdir}/{basename}")
                        slices = apple_slices(data) if target == "ios-sim" else {"arm64": data}
                        for cpu, part in sorted(slices.items()):
                            yield inspect(work, target, cpu, form, part, revision, sha)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    for key in ("linux", "native", "android", "ios", "prepared", "output"):
        p.add_argument("--" + key, type=Path, required=True)
    p.add_argument(
        "--ios-prepared", type=Path, help="Independent iOS preparation directory for a separate checkout"
    )
    p.add_argument("--revision", required=True, help="40-character commit of the desktop SDKs")
    p.add_argument(
        "--version", default="0.2.0", help="desktop version, also checked on mobile with --candidate"
    )
    p.add_argument(
        "--candidate",
        action="store_true",
        help="require both mobile SDKs to use the same revision as desktop",
    )
    p.add_argument("--archive-plugin-data", action="store_true",
                   help="require the three plugin error objects in every desktop archive")
    args = p.parse_args()
    require(re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", args.version), "numeric SDK version required")
    require(re.fullmatch("[a-f0-9]{40}", args.revision), "full commit required")
    rows = []
    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(tmp)
        for arch in ARCHES:
            rows.extend(
                desktop(
                    folder, args.linux / f"sdk-{arch}.zip", "linux", arch, args.revision, args.version,
                    archive_plugin_data=args.archive_plugin_data,
                )
            )
        for key, platform, arch in [
            ("macos-arm64", "macos", "arm64"),
            ("windows-x86_64-gnu", "windows", "x86_64"),
        ]:
            rows.extend(
                desktop(
                    folder, args.native / f"sdk-{key}.zip", platform, arch, args.revision, args.version,
                    archive_plugin_data=args.archive_plugin_data,
                )
            )
        for platform in ("android", "ios"):
            prepared = args.ios_prepared if platform == "ios" and args.ios_prepared else args.prepared
            if args.candidate:
                require(
                    MOBILE["version"](prepared) == args.version
                    and (prepared / "COMMIT").read_text().strip() == args.revision,
                    "candidate mobile SDK differs from desktop",
                )
            rows.extend(mobile(folder, getattr(args, platform), platform, prepared))
    require(
        len(rows) == len({(r["platform"], r["arch"], r["form"]) for r in rows}) == 19,
        "missing platform or provider",
    )
    args.output.mkdir(parents=True, exist_ok=True)
    write(args.output, "sdks", rows)
    print(len(rows), "library slices with 466 stable symbols")


if __name__ == "__main__":
    main()
