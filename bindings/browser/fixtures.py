# SPDX-License-Identifier: LGPL-3.0-or-later
"""Local deterministic fixtures shared by both native and WebAssembly clients."""
import csv
import json
import os
from pathlib import Path
import sys

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]


def prepare(folder):
    folder.mkdir(parents=True, exist_ok=True)
    # Only use the file builder from P23. It needs no shared libraries or codecs.
    for key in ("P235_WORK", "P235_REF", "P235_REPORT"):
        os.environ.setdefault(key, str(folder))
    sys.path.insert(0, str(ROOT / "benchmarks/c-api/p235"))
    from boxes import Directory, atom, aux, clap, ispe, pixi
    from common import ALPHA

    for name in ("plain", "alpha", "prem", "album", "tiles", "broken"):
        album = name == "album"
        doc = Directory("heic", primary=5 if album else 1)
        if name == "tiles":
            doc.add(1, b"grid", bytes.fromhex("00000001007e0040"), [ispe(126, 64), pixi(8)])
            for i in (2, 3):
                doc.image(i)
            doc.link(b"dimg", 1, 2, 3)
        else:
            doc.image(1, visible=True, info=b"first\0")
        if album:
            doc.image(5, clap(48, 40), atom(b"irot", b"\1"), info=b"second\0")
            doc.add(9, b"mime", b"<x/>", info=b"note\0application/rdf+xml\0\0")
            doc.link(b"cdsc", 9, 5)
            doc.add(10, b"uri ", b"payload", info=b"uri-ref\0urn:example:test\0")
        if name in ("alpha", "prem"):
            doc.image(2, aux(ALPHA))
            doc.link(b"auxl", 2, 1)
            if name == "prem":
                doc.link(b"prem", 1, 2)
        if name == "broken":
            # Keep a valid directory and no complete coded picture.
            doc.data[8:] = bytes(len(doc.data) - 8)
        (folder / name).write_bytes(doc.encode(idat=not album))
    doc = Directory("avif")
    doc.image(1)
    (folder / "av1").write_bytes(doc.encode())
    with (ROOT / "docs/c-abi-layout.csv").open() as fp:
        values = {row[1]: int(row[6]) for row in csv.reader(fp) if row[0] == "constant"}
    aliases = {"heif_chroma_monochrome": "heif_chroma_planar",
               "heif_chroma_interleaved_24bit": "heif_chroma_interleaved_RGB",
               "heif_chroma_interleaved_32bit": "heif_chroma_interleaved_RGBA",
               "heif_colorspace_nonvisual": "heif_colorspace_custom"}
    api = []
    with (ROOT / "docs/compatibility/bindings.csv").open() as fp:
        for cat, group, name, *_ in csv.reader(fp):
            if not cat.startswith("JS "):
                continue
            if cat == "JS 成员" and group != "heif_error":
                api.append(["constant", group, name, values[aliases.get(name, name)]])
            else:
                api.append(["field" if group == "heif_error" else "type" if cat == "JS 类型" else "call",
                            group, name, None])
    (folder / "api.json").write_text(json.dumps(api))


if __name__ == "__main__":
    prepare(Path(sys.argv[1]))
