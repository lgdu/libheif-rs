# SPDX-License-Identifier: LGPL-3.0-or-later
"""Build the Node-API module against the same libheif headers as the C probes."""
import argparse
import csv
import json
import os
import pathlib
import subprocess

ROOT = pathlib.Path(__file__).resolve().parents[2]


def build(work, prefix, source):
    work.mkdir(parents=True, exist_ok=True)
    subprocess.run([
        os.environ.get("CC", "cc"), "-std=c11", "-Wall", "-Wextra", "-Werror",
        "-Wno-deprecated-declarations", "-O2", "-fPIC", "-shared",
        "-I" + os.environ.get("NODE_INCLUDE", "/usr/include/node"),
        "-I" + str(prefix / "include"), "-L" + str(prefix / "lib"),
        str(ROOT / "bindings/node/bridge.c"), "-lheif", "-o", str(work / "bridge.node")
    ], check=True)
    # Derive the enum values from the pinned C ABI probe, including old aliases.
    with (ROOT / "docs/c-abi-layout.csv").open() as fp:
        values = {row[1]: int(row[6]) for row in csv.reader(fp) if row[0] == "constant"}
    aliases = {"heif_chroma_monochrome": "heif_chroma_planar",
               "heif_chroma_interleaved_24bit": "heif_chroma_interleaved_RGB",
               "heif_chroma_interleaved_32bit": "heif_chroma_interleaved_RGBA",
               "heif_colorspace_nonvisual": "heif_colorspace_custom"}
    enums = {}
    with (ROOT / "docs/compatibility/bindings.csv").open() as fp:
        for category, group, name, *_ in csv.reader(fp):
            if category == "JS 成员" and group != "heif_error":
                enums.setdefault(group, {})[name] = values[aliases.get(name, name)]
    (work / "enums.json").write_text(json.dumps(enums))
    pre = (ROOT / "bindings/node/pre.js.in").read_text()
    post = (source / "post.js").read_text()
    (work / "libheif.js").write_text(pre + "\n" + post + "\nreturn Module\n}\n")


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("work", type=pathlib.Path)
    p.add_argument("prefix", type=pathlib.Path)
    p.add_argument("source", type=pathlib.Path)
    build(**vars(p.parse_args()))
