#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Replay every pinned public input through strict and opt-in imported writes."""

import argparse
from collections import Counter
import csv
from hashlib import sha256
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import compare
from compare import require

STRICT = "0/0 4/0 0 4/0 4/0 4/0 0"
SUCCESS = "0/0 9/5000 1 0/0 9/5000 0/0 1"
SENTINEL = b"before write"


def boxes(data):
    """Small independent ISO box walk, with 64-bit and final boxes."""
    while data:
        require(len(data) >= 8, "short box header")
        size = int.from_bytes(data[:4], "big")
        header = 8
        if size == 1:
            header = 16
            size = int.from_bytes(data[8:16], "big")
        elif not size:
            size = len(data)
        require(header <= size <= len(data), "box outside parent")
        yield bytes(data[4:8]), data[header:size]
        data = data[size:]


def property_links(iprp):
    """Resolve both ipma versions, including entities such as stereo groups."""
    entries = list(boxes(iprp))
    table, = [list(boxes(data)) for kind, data in entries if kind == b"ipco"]
    result = {}
    for kind, data in entries:
        if kind != b"ipma":
            continue
        require(len(data) >= 8 and data[0] <= 1 and int.from_bytes(data[1:4], "big") <= 1, "ipma")
        owner_bytes, width = 2 + 2 * data[0], 1 + data[3]
        flag = 1 << (8 * width - 1)
        offset = 8
        for _ in range(int.from_bytes(data[4:8], "big")):
            require(offset + owner_bytes < len(data), "ipma row")
            owner = int.from_bytes(data[offset:offset + owner_bytes], "big")
            require(owner not in result, "duplicate property owner")
            links = result[owner] = []
            offset += owner_bytes
            count = data[offset]
            offset += 1
            require(offset + count * width <= len(data), "ipma indices")
            for _ in range(count):
                field = int.from_bytes(data[offset:offset + width], "big")
                offset += width
                if not field:
                    continue
                index = field & (flag - 1)
                require(0 < index <= len(table), "property index")
                links.append((bool(field & flag), *table[index - 1]))
        require(offset == len(data), "ipma trailing bytes")
    return result


def media(data):
    kinds = {b"mdat", b"idat", b"dinf", b"grpl", b"hdlr", b"pitm", b"iprp", b"iref", b"iinf"}
    payloads = {k: [] for k in kinds}
    ftyp = []
    for kind, box in boxes(memoryview(data)):
        if kind == b"ftyp":
            ftyp.append(bytes(box))
        if kind == b"mdat":
            payloads[kind].append(box)
        if kind == b"meta":
            for tag, sub in boxes(box[4:]):
                if tag == b"iprp":
                    payloads[tag].append(property_links(sub))
                elif tag == b"iinf":
                    # Only the entry-count width is normalized on output.
                    payloads[tag].append(list(boxes(sub[6 if sub[0] == 0 else 8:])))
                elif tag == b"iref" and len(sub) == 4:
                    continue  # An empty reference table can be omitted.
                elif tag in kinds:
                    payloads[tag].append(sub)
    require(len(ftyp) == 1 and len(ftyp[0]) >= 8 and len(ftyp[0]) % 4 == 0, "ftyp")
    return ftyp[0], payloads


def check_edit(data, edited):
    before, protected = media(data)
    after, output = media(edited)
    require(after[:8] == before[:8], "major brand or minor version changed")

    def brands(ftyp):
        return Counter(ftyp[i:i + 4] for i in range(8, len(ftyp), 4))

    require(brands(after) == brands(before) + Counter([b"p024"]), "unexpected compatible brand")
    for name, parts in protected.items():
        require(parts == output[name], f"{name} data changed")
    return int(bool(protected[b"dinf"])), int(bool(protected[b"grpl"]))


def write(args, root, provider, op, expected):
    library = getattr(args, provider)
    env = dict(os.environ, LD_BIND_NOW="1")
    env["LD_LIBRARY_PATH"] = os.pathsep.join(filter(None, [str(library.parent), env.get("LD_LIBRARY_PATH")]))
    output = root / "written.bin"
    stream = root / "stream.bin"
    output.write_bytes(SENTINEL)
    stream.write_bytes(SENTINEL)
    run = subprocess.run([args.write_client, library, "borrow", op, "0"], cwd=root,
                         capture_output=True, text=True, env=env, timeout=120)
    status = run.stdout.strip().rstrip(",").replace(",", " ")
    require(run.returncode == 0 and status == expected,
            f"{provider}/{op}: {run.returncode}, got {status}, expected {expected}, {run.stderr[-400:]}")
    result = output.read_bytes()
    if status == SUCCESS:
        require(result and result == stream.read_bytes(), "file and callback differ after retry")
        return result
    if provider != "original":
        require(result == SENTINEL, "Rust changed the destination on failure")
    require(stream.read_bytes() == (b"" if status == STRICT else SENTINEL), "unexpected callback output")
    return None


def run_case(args, case, row):
    codec, source, name, path, digest = case
    data = path.read_bytes()
    require(sha256(data).hexdigest() == digest, "public input digest")
    require((codec, source, name) == (row["set"], row["source"], row["path"]), "C read manifest order")
    with TemporaryDirectory() as tmp:
        root = Path(tmp)
        (root / "source.bin").write_bytes(data)
        statuses = {}
        for side in ("original", "rust"):
            error = row[side + "_error"] + "/" + row[side + "_suberror"]
            status = error if row[side + "_stage"] == "read" else STRICT
            write(args, root, side, "copy", status)
            statuses[side] = status
        expected = SUCCESS if statuses["rust"] == STRICT else statuses["rust"]
        copied = write(args, root, "editable", "copy", expected)
        require(copied is None or copied == data, "unchanged copy differs")
        edited = write(args, root, "editable", "brand", expected)
        result = dict(codec=codec, source=source, path=name, original=statuses["original"],
                      rust=statuses["rust"], copy=expected, brand=expected, input_sha256=digest,
                      copy_sha256="", brand_sha256="", dinf="", grpl="", original_reopen="", rust_reopen="")
        if edited is not None:
            result["dinf"], result["grpl"] = check_edit(data, edited)
            result["copy_sha256"] = sha256(copied).hexdigest()
            result["brand_sha256"] = sha256(edited).hexdigest()
            for side in ("original", "rust"):
                actual = compare.read(args.read_client, getattr(args, side), root / "written.bin", "borrow")
                reference = [row[side + "_" + field] for field in compare.VALUES]
                require(actual == reference, f"{side}: reopening changed {reference} to {actual}")
                result[side + "_reopen"] = actual[-1] or "/".join(actual[:3])
        return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ("read-client", "write-client", "original", "rust", "editable"):
        parser.add_argument("--" + flag, type=lambda s: Path(s).absolute(), required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--heic", type=Path, default=compare.TARGET / "heic-public/data")
    parser.add_argument("--avif", type=Path, default=compare.TARGET / "avif-iso/official")
    args = parser.parse_args()
    require(len({p.resolve() for p in (args.original, args.rust, args.editable)}) == 3, "distinct providers")
    results = []
    with compare.GOLDEN.open() as baseline:
        for case, row in zip(compare.cases(args), csv.DictReader(baseline), strict=True):
            try:
                results.append(run_case(args, case, row))
            except Exception as exc:
                raise RuntimeError(f"{case[1]}/{case[2]}: {exc}") from exc
            if len(results) % 50 == 0:
                print("public write", len(results), flush=True)
    require(len(results) == 357 and sum(r["brand"] == SUCCESS for r in results) == 353, "incomplete replay")
    args.output.parent.mkdir(parents=True, exist_ok=True)
    with args.output.open("w", newline="") as stream:
        writer = csv.DictWriter(stream, fieldnames=list(results[0]), lineterminator="\n")
        writer.writeheader()
        writer.writerows(results)
    print("reopened", Counter(r["codec"] for r in results if r["brand_sha256"]))


if __name__ == "__main__":
    main()
