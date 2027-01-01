#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Read-only, optional edit and read-back checks over the same 357 pinned inputs."""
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
from p24.public_write import boxes, compare, media, require

MARKER = "<x:xmpmeta xmlns:x='adobe:ns:meta/' x:xmptk='libheif-rs P25 重写'/>".encode()


def packets(data):
    """Reassemble every local iloc entry independently of both implementations."""
    meta, = [b[4:] for k, b in boxes(memoryview(data)) if k == b"meta"]
    table = {k: b for k, b in boxes(meta)}
    iloc = table[b"iloc"]
    pos = 0

    def read(width):
        nonlocal pos
        require(pos + width <= len(iloc), "short iloc")
        pos += width
        return int.from_bytes(iloc[pos - width:pos], "big")

    version = read(4) >> 24
    require(version <= 2, "iloc version")
    offset, length = divmod(read(1), 16)
    base, index = divmod(read(1), 16)
    result = {}
    width = 4 if version == 2 else 2
    for _ in range(read(width)):
        item = read(width)
        method = read(2) if version else 0
        require(method in (0, 1) and not read(2) and item not in result, "non-local or repeated item")
        source = table[b"idat"] if method else data
        origin = read(base)
        chunks = []
        for _ in range(read(2)):
            if version:
                read(index)
            start = origin + read(offset)
            size = read(length)
            end = start + size if size else len(source)
            require(start <= end <= len(source), "extent outside input")
            if end > start:
                chunks.append(memoryview(source)[start:end])
        result[item] = chunks
    require(pos == len(iloc), "trailing iloc")
    return result


def unchanged(data, added, restored, primary, target, block):
    before = packets(data)
    during = packets(added)
    require(during.pop(block) == [MARKER] and before == during == packets(restored), "packet change")
    brand, old = media(data)
    current, mid = media(added)
    final, new = media(restored)
    require(brand == current == final, "file type")
    for name, parts in old.items():
        require(parts == new[name], f"restore changed {name}")
        if name not in (b"pitm", b"iinf", b"iref", b"idat"):
            require(parts == mid[name], f"edit changed {name}")
    require(old[b"iinf"][0] == mid[b"iinf"][0][:-1], "information entries")
    require(b"".join(old[b"idat"]) + MARKER == b"".join(mid[b"idat"]), "idat contents")
    for graph, expected in ((old, primary), (mid, target)):
        value, = graph[b"pitm"]
        require(int.from_bytes(value[4:], "big") == expected, "primary mismatch")
    links, = mid[b"iref"]
    width = 4 if links[0] else 2
    edges = list(boxes(links[4:]))
    require(edges[:-1] == (list(boxes(old[b"iref"][0][4:])) if old[b"iref"] else []), "old edges")
    require(edges[-1] == (b"cdsc", block.to_bytes(width, "big") + b"\0\1" + target.to_bytes(width, "big")),
            "new metadata association")
    return len(before)


def invoke(args, side, root, *params):
    library = getattr(args, side)
    env = dict(os.environ, LD_BIND_NOW="1")
    env["LD_LIBRARY_PATH"] = os.pathsep.join(filter(None, [str(library.parent), env.get("LD_LIBRARY_PATH")]))
    env.pop("LD_PRELOAD", None)
    run = subprocess.run([args.client, library, "edit" if side == "editable" else "read", *params],
                         env=env, cwd=root, capture_output=True, text=True, timeout=120)
    require(run.returncode == 0, f"{side} {run.returncode}: {run.stderr[-400:]}")
    return run.stdout.strip().split()


def run_case(args, case, row):
    codec, source, name, path, digest = case
    data = path.read_bytes()
    require(sha256(data).hexdigest() == digest, "input digest")
    require((codec, source, name) == (row["set"], row["source"], row["path"]), "manifest order")
    with TemporaryDirectory() as tmp:
        root = Path(tmp)
        local = root / "source.bin"
        local.write_bytes(data)
        calls = {}
        for side in ("original", "rust", "editable"):
            result = invoke(args, side, root)
            provider = "rust" if side == "editable" else side
            expected = (row[provider + "_error"] + "/" + row[provider + "_suberror"]
                        if row[provider + "_stage"] == "read" else "0/0")
            require(result[0] == expected, f"{side} read {result}, expected {expected}")
            if expected == "0/0":
                require(len(result) == 5 + (side == "editable") and result[4] == "0/0",
                        f"{side} addition {result}")
                require(result[1] == row[provider + "_id"] or not row[provider + "_id"], "primary ID")
            else:
                require(len(result) == 1, "continued after read failure")
            calls[side] = result
            require(local.read_bytes() == data, "modified input")
        require(calls["editable"][:5] == calls["rust"], "opt-in read or edit inconsistency")
        record = dict(codec=codec, source=source, path=name, input_sha256=digest,
                      **{k: " ".join(v) for k, v in calls.items()}, action="read-error",
                      packets="", added_sha256="", restored_sha256="", original_reopen="", rust_reopen="")
        if calls["editable"][0] != "0/0":
            return record
        primary, target, count, block = (int(calls["editable"][i]) for i in (1, 2, 3, 5))
        require((primary != target) == (count > 1), "alternate primary selection")
        record["action"] = "switch" if primary != target else "reselect"
        added = (root / "added.bin").read_bytes()
        restored = (root / "restored.bin").read_bytes()
        require(restored == (root / "again.bin").read_bytes(), "unstable repeated restoration")
        record["packets"] = unchanged(data, added, restored, primary, target, block)
        record["added_sha256"] = sha256(added).hexdigest()
        record["restored_sha256"] = sha256(restored).hexdigest()
        for side in ("original", "rust"):
            check = invoke(args, side, root, "added.bin", str(block))
            require(check == ["0/0", str(target), str(block)], f"{side} addition reopen {check}")
            read = compare.read(args.read_client, getattr(args, side), root / "restored.bin", "borrow")
            expected = [row[side + "_" + field] for field in compare.VALUES]
            require(read == expected, f"{side} restore {read}, expected {expected}")
            record[side + "_reopen"] = read[-1] or "/".join(read[:3])
        return record


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ("client", "read-client", "original", "rust", "editable"):
        parser.add_argument("--" + flag, type=lambda p: Path(p).absolute(), required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--heic", type=Path, default=compare.TARGET / "heic-public/data")
    parser.add_argument("--avif", type=Path, default=compare.TARGET / "avif-iso/official")
    args = parser.parse_args()
    require(len({p.resolve() for p in (args.original, args.rust, args.editable)}) == 3, "distinct providers")
    rows = []
    with compare.GOLDEN.open() as baseline:
        for case, row in zip(compare.cases(args), csv.DictReader(baseline), strict=True):
            try:
                rows.append(run_case(args, case, row))
            except Exception as exc:
                raise RuntimeError(f"{case[1]} / {case[2]}: {exc}") from exc
            if not len(rows) % 50:
                print("public edit", len(rows), flush=True)
    stats = Counter(row["action"] for row in rows)
    require(len(rows) == 357 and stats["read-error"] == 4 and stats["switch"], "incomplete edit replay")
    args.output.parent.mkdir(parents=True, exist_ok=True)
    with args.output.open("w", newline="") as stream:
        out = csv.DictWriter(stream, fieldnames=list(rows[0]), lineterminator="\n")
        out.writeheader()
        out.writerows(rows)
    print("public edit", stats)


if __name__ == "__main__":
    main()
