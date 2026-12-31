# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compile original headers without linking the historical implementation."""

import csv
import hashlib
import io
import os
from pathlib import Path, PurePosixPath
import re
import subprocess
import sys
import tarfile
from common import CODECS, HERE, LIBS, ROOT, WORK, check, save

VERSIONS = [4, 5, 5, 5, 6, 7, 8, 9, 10]
DOCS = ROOT / "docs"


def read(path):
    with path.open(encoding="utf-8", newline="") as f:
        return list(csv.DictReader(f))


def prepare_old():
    rows = read(HERE / "headers.csv")
    check(len(rows) == len(VERSIONS))
    paths = []
    for i, row in enumerate(rows):
        version = row["version"]
        filename = f"libheif-{version}.tar.gz"
        url = f"https://github.com/strukturag/libheif/releases/download/v{version}/{filename}"
        cache = os.getenv("P235_HEADERS_CACHE")
        data = (
            (Path(cache) / f"{version}.tar.gz").read_bytes()
            if cache
            else subprocess.check_output(
                [
                    "curl",
                    "-fsSL",
                    "--proto",
                    "=https",
                    "--proto-redir",
                    "=https",
                    "--retry",
                    "4",
                    "--max-time",
                    "90",
                    url,
                ]
            )
        )
        check(hashlib.sha256(data).hexdigest() == row["sha256"], version)
        root = WORK / "old" / version / "libheif"
        root.mkdir(parents=True, exist_ok=True)
        with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as f:
            (directory,) = (
                PurePosixPath(t.name).parent for t in f if t.isfile() and t.name.endswith("/heif.h")
            )
            for t in f:
                p = PurePosixPath(t.name)
                if (
                    not t.isfile()
                    or p.parent != directory
                    or not re.fullmatch(r"heif(?:_\w+)?\.h(?:\.in)?", p.name)
                ):
                    continue
                if p.name != "heif_version.h":
                    (root / p.name).write_bytes(f.extractfile(t).read())
        for name in ("heif.h", "heif_cxx.h", "heif_plugin.h"):
            check((root / name).is_file(), version, name)
        # Apply the original CMake version substitutions only. The test
        # application controls discovery with its temporary search path.
        source = (root / "heif_version.h.in").read_text()
        for key, value in zip(("MAJOR", "MINOR", "PATCH"), version.split(".")):
            source = source.replace("@PROJECT_VERSION_" + key + "@", value)
        (root / "heif_version.h").write_text(source.replace("@PLUGIN_DIRECTORY@", ""))
        paths.append(f"{version} {VERSIONS[i]}")
    (WORK / "versions").write_text("\n".join(paths + ["1.23.7 10"]) + "\n")


def c_layout(headers):
    names = sorted(
        p.name for p in headers.glob("heif*.h") if p.name not in ("heif_cxx.h", "heif_experimental.h")
    )
    rows = read(DOCS / "c-abi-layout.csv")
    symbols = read(DOCS / "c-abi-symbols.csv")
    check(len(rows) == 673 and len(symbols) == 466)
    lines = ["#include <stddef.h>", "#include <stdio.h>"] + [f"#include <libheif/{n}>" for n in names]

    def assert_c(expression, label):
        lines.append(f'_Static_assert(({expression}),"{label}");')

    for r in rows:
        name, kind, decl = r["name"], r["kind"], r["declaration"]
        if kind == "constant":
            assert_c(f"(long long){name}=={r['value']}LL", name)
            continue
        if "." in name:
            tag, path = name.split(".", 1)
            expr = f"__typeof__(((struct {tag}*)0)->{path})"
            assert_c(f"offsetof(struct {tag},{path})=={r['offset']}", name)
            if decl != "anonymous struct":
                assert_c(f"__builtin_types_compatible_p({expr},{decl})", name)
        elif kind == "enum":
            expr = "enum " + name
        elif kind == "alias":
            expr = name
            assert_c(f"__builtin_types_compatible_p({name},{decl})", name)
        else:
            check(kind in ("struct", "opaque-pointer"), r)
            expr = decl
        assert_c(f"sizeof({expr})=={r['size']} && _Alignof({expr})=={r['align']}", name)
    for r in symbols:
        assert_c(f"__builtin_types_compatible_p(__typeof__({r['name']}),{r['signature']})", r["name"])
    lines.append("int main(void){")
    # Enum signedness is observable independently of object size or offsets.
    for r in rows:
        if r["kind"] == "enum":
            name = r["name"]
            lines.append(
                f'printf("{name},%d\\n",__builtin_types_compatible_p(enum {name},{r["declaration"]}));'
            )
    lines.append("return 0;}")
    (WORK / "layout.c").write_text("\n".join(lines) + "\n")


def compare():
    # Compile once and replay against both DSOs. A common error (wrong include
    # directory, empty output or lost crop) must not count as agreement.
    upstream, rust = (
        [row for row in csv.reader((WORK / side / "history.txt").read_text().splitlines())]
        for side in LIBS
    )
    check(upstream == rust and len(rust) == 100, "historical header clients")
    releases = read(HERE / "headers.csv")
    versions = [r["version"] for r in releases] + ["1.23.7"]
    sizes = [56, 72, 72, 72, 80, 88, 112, 120, 120, 120]
    expected = {
        (lang, v, str(codec), str(ignore))
        for v in versions
        for codec in range(len(CODECS))
        for lang in ("C", "C++", "C++/options")
        for ignore in range(1 if lang == "C++" else 2)
    }
    pixels = {}
    for row in rust:
        lang, v, opts, n, reader, dec, enc, error, codec, ignore, w, h, digest = row
        expected.remove((lang, v, codec, ignore))
        i = versions.index(v)
        check(int(opts) == (VERSIONS + [10])[i] and int(n) == sizes[i], row)
        check(
            (int(reader), int(dec), int(enc), int(error))
            == (40 if i < 4 else 72, 88 if i < 5 else 96 if i < 6 else 144, 216 if i < 6 else 264, 16),
            row,
        )
        check(w == h == ("64" if ignore == "0" else "256"), row)
        check(
            re.fullmatch("[0-9a-f]{16}", digest)
            and pixels.setdefault((codec, ignore), digest) == digest,
            row,
        )
        row[8] = CODECS[int(codec)]
    check(not expected and len(set(pixels.values())) == 4)
    save(
        "history",
        "client headers options_version option_bytes reader_bytes decoder_bytes encoder_bytes error_bytes codec ignore width height fnv64",
        rust,
    )

    enums = [row for row in csv.reader((WORK / "enum.txt").read_text().splitlines())]
    names = [r["name"] for r in read(DOCS / "c-abi-layout.csv") if r["kind"] == "enum"]
    check(len(enums) == 38 and [n for n, _ in enums] == names)
    check(all(m in ("0", "1") for _, m in enums))
    save("c-enums", "enum same_type_as_linux", enums)


if __name__ == "__main__":
    if sys.argv[1] == "prepare":
        c_layout(Path(sys.argv[2]) / "libheif")
        prepare_old()
    elif sys.argv[1] == "compare":
        compare()
    else:
        raise SystemExit("expected prepare or compare")
