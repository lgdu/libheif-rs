#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Reuse the same item and metadata IDs across successful edits and a reload."""

from argparse import ArgumentParser
from concurrent.futures import ProcessPoolExecutor
from contextlib import ExitStack
import csv
import ctypes as c
from hashlib import sha256
from itertools import product
from multiprocessing import get_context
import os
from pathlib import Path
import sys
from tempfile import TemporaryDirectory

from overlaps import Error, library, ok, opened, packets, require, verify


def original(path, files):
    lib = library(path, False)
    for data, blocks in files:
        with opened(lib, data, blocks):
            pass
    return len(files)


def run(rust, source, output):
    add = rust.heif_context_add_XMP_metadata2
    add.argtypes = [c.c_void_p, c.c_void_p, c.c_void_p, c.c_int, c.c_int]
    add.restype = Error
    remove = rust.heif_rs_context_remove_metadata
    contents = packets(source)
    rows, snapshots = [], [(source, {})]
    with opened(rust, source, {}) as (ctx, first), ExitStack() as handles:
        def current():
            h = c.c_void_p()
            ok(rust.heif_context_get_primary_image_handle(ctx, c.byref(h)))
            handles.callback(rust.heif_image_handle_release, h)
            return h

        def save(blocks):
            ok(rust.heif_context_write_to_file(ctx, os.fsencode(output)))
            data = output.read_bytes()
            expected = {key: [payload] for key, payload in blocks.items()}
            require(packets(data) == {**contents, **expected}, "unexpected media or XMP data")
            with opened(rust, data, blocks):
                pass
            snapshots.append((data, blocks))
            return sha256(data).hexdigest()

        def rejected(status):
            require((status.code, status.sub) == (5, 2000), "unexpected old owner status")
            return f"{status.code}/{status.sub}"

        owners = []
        for i in range(1, 17):
            data = f"<x:xmpmeta xmlns:x='adobe:ns:meta/' serial='{i:02}'/>".encode()
            # Addition addresses the image in the same file. Detaching an
            # item by ID requires the owner of the current snapshot.
            ok(add(ctx, first, data, len(data), 0))
            live = current()
            verify(rust, live, {2: data})
            stale = [rejected(remove(ctx, first, 2))]
            for old, payload in owners:
                verify(rust, old, {2: payload})
                stale.append(rejected(remove(ctx, old, 2)))
            verify(rust, first, {})
            changed = save({2: data})
            ok(remove(ctx, live, 2))
            verify(rust, live, {2: data})
            verify(rust, current(), {})
            rows.append(dict(edit=i, reused_id=2, old_owners=len(owners), rejected=len(stale),
                             stale=stale[0], added_sha256=changed, restored_sha256=save({})))
            owners.append((live, data))

        # The input memory is kept alive through release of every handle.
        # Re-open a positive snapshot with the same item IDs on the same context.
        last, blocks = snapshots[-2]
        ok(rust.heif_context_read_from_memory_without_copy(ctx, last, len(last), None))
        live = current()
        verify(rust, live, blocks)
        for (old, payload), row in zip(owners, rows, strict=True):
            row["reloaded_add"] = rejected(add(ctx, old, payload, len(payload), 0))
            row["reloaded_remove"] = rejected(remove(ctx, old, 2))
            verify(rust, old, {2: payload})
        verify(rust, live, blocks)
        ok(remove(ctx, live, 2))
        verify(rust, current(), {})
        require(save({}) == rows[-1]["restored_sha256"], "reload changed restored file")
    return rows, snapshots


def main():
    p = ArgumentParser(description=__doc__)
    for name in ("original", "editable", "output"):
        p.add_argument("--" + name, type=Path, required=True)
    args = p.parse_args()
    require(not args.original.samefile(args.editable), "need separate libraries")
    rust = library(args.editable, True)
    sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "p235"))
    with TemporaryDirectory() as tmp, ProcessPoolExecutor(1, mp_context=get_context("spawn")) as pool:
        os.environ.update(P235_REF=str(args.original.parent), P235_WORK=tmp, P235_REPORT=tmp)
        from boxes import Directory

        results = []
        for codec, local in product(("avif", "heic"), (False, True)):
            directory = Directory(codec)
            directory.image(1)
            rows, files = run(rust, bytes(directory.encode(local)), Path(tmp) / "edited.heif")
            require(pool.submit(original, args.original, files).result() == 34, "incomplete original replay")
            for row in rows:
                results.append(dict(codec=codec, storage="idat" if local else "mdat", **row))
            print(codec, "idat" if local else "mdat", len(rows), "edits,", len(files), "readbacks")
    args.output.parent.mkdir(parents=True, exist_ok=True)
    with args.output.open("w", newline="") as f:
        w = csv.DictWriter(f, fieldnames=list(results[0]), lineterminator="\n")
        w.writeheader()
        w.writerows(results)


if __name__ == "__main__":
    main()
