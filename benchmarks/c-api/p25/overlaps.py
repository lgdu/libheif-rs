#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Enumerate two two-extent MIME blocks in four bytes of shared storage.

Run with separate installed Linux libraries. The public reference reopens each
input and output. Only the opt-in Rust extension can detach an imported block.
"""
from argparse import ArgumentParser
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from contextlib import contextmanager
import csv
import ctypes as c
from functools import cache
from hashlib import sha256
from itertools import combinations, product
from multiprocessing import get_context
import os
from pathlib import Path
from struct import pack_into, unpack_from
import sys
from tempfile import TemporaryDirectory

from public_edit import packets
from p24.public_write import boxes, require


class Error(c.Structure):
    _fields_ = [("code", c.c_int), ("sub", c.c_int), ("message", c.c_char_p)]


def ok(err):
    require(not err.code, (err.code, err.sub, err.message))


@cache
def library(path, editable):
    module = c.CDLL(os.fspath(path.resolve(strict=True)))
    ptr = c.c_void_p
    item = c.c_uint32

    def bind(name, result, *args):
        f = getattr(module, "heif_" + name)
        f.argtypes, f.restype = args, result

    bind("context_alloc", ptr)
    bind("context_free", None, ptr)
    bind("context_read_from_memory_without_copy", Error, ptr, ptr, c.c_size_t, ptr)
    bind("context_get_primary_image_handle", Error, ptr, c.POINTER(ptr))
    bind("image_handle_release", None, ptr)
    bind("image_handle_get_number_of_metadata_blocks", c.c_int, ptr, c.c_char_p)
    bind("image_handle_get_metadata_size", c.c_size_t, ptr, item)
    bind("image_handle_get_metadata", Error, ptr, item, ptr)
    bind("context_write_to_file", Error, ptr, c.c_char_p)
    bind("get_version", c.c_char_p)
    require(hasattr(module, "heif_rs_context_remove_metadata") == editable, "wrong imported writer")
    if editable:
        bind("rs_context_remove_metadata", Error, ptr, ptr, item)
    else:
        require(module.heif_get_version() == b"1.23.7", "wrong reference library")
    return module


def verify(lib, h, blocks):
    require(lib.heif_image_handle_get_number_of_metadata_blocks(h, None) == len(blocks), "MIME count")
    for key, expected in blocks.items():
        require(lib.heif_image_handle_get_metadata_size(h, key) == len(expected), "MIME size")
        value = c.create_string_buffer(len(expected))
        ok(lib.heif_image_handle_get_metadata(h, key, value))
        require(value.raw == expected, (key, value.raw, expected))


@contextmanager
def opened(lib, data, blocks):
    ctx, h = lib.heif_context_alloc(), c.c_void_p()
    require(ctx, "context allocation")
    try:
        ok(lib.heif_context_read_from_memory_without_copy(ctx, data, len(data), None))
        ok(lib.heif_context_get_primary_image_handle(ctx, c.byref(h)))
        verify(lib, h, blocks)
        yield ctx, h
    finally:
        if h.value:
            lib.heif_image_handle_release(h)
        lib.heif_context_free(ctx)


def reference_batch(path, batch):
    # Use spawn, not fork. This process loads only the reference SONAME,
    # and receives owned byte strings, never C handles or pointers.
    ref = library(path, False)
    for encoded, first, final, blocks in batch:
        with opened(ref, encoded, blocks), opened(ref, first, {3: blocks[3]}), opened(ref, final, {}):
            pass


def cases():
    # Every non-empty half-open interval in four bytes, in declaration order.
    spans = list(combinations(range(5), 2))
    for a, b, x, y in product(spans, repeat=4):
        drop = set(range(*a)) | set(range(*b))
        keep = set(range(*x)) | set(range(*y))
        relation = ("disjoint" if not drop & keep else "equal" if drop == keep else
                    "contained" if drop < keep else "containing" if keep < drop else "partial")
        yield relation, (a, b, x, y), drop - keep, drop | keep


def run(codec, local, output, ref, rust, pool):
    from boxes import Directory

    d = Directory(codec)
    d.image(1)
    pos = len(d.data)
    original = b"ABCD"
    for key, data in ((2, original), (3, b"unused")):
        d.add(key, b"mime", data, info=b"meta\0text/plain\0\0", repeats=2)
        d.link(b"cdsc", key, 1)
    template = bytearray(d.encode(local))
    loc = template.index(b"iloc") + 12
    offsets = []
    for key, n in ((1, 1), (2, 2), (3, 2)):
        item, mode, external, base, count = unpack_from(">HHHIH", template, loc)
        require((item, mode, external, count) == (key, local, 0, n) and base >= 3, "template")
        if key > 1:
            offsets += [loc + 12, loc + 20]
        loc += 12 + 8*n
    counts = defaultdict(Counter)
    hashes = defaultdict(sha256)
    batch = []

    def storage(data, removed):
        body = dict(boxes(data))
        # mdat bytes stay in place. Only unshared idat bytes are reclaimable.
        payload = dict(boxes(body[b"meta"][4:]))[b"idat"] if local else body[b"mdat"]
        wanted = bytes(v for i, v in enumerate(d.data) if not local or i - pos not in removed)
        require(payload == wanted, ("padding or shared storage changed", codec, local, removed))
        return len(d.data) - len(payload)

    for category, layout, removed, both in cases():
        for off, (start, end) in zip(offsets, layout, strict=True):
            pack_into(">II", template, off, pos + start - 3, end - start)
        encoded = bytes(template)
        blocks = {i: b"".join(original[a:b] for a, b in spans)
                  for i, spans in ((2, layout[:2]), (3, layout[2:]))}
        keep = {3: blocks[3]}
        with opened(rust, encoded, blocks) as (ctx, before):
            ok(rust.heif_rs_context_remove_metadata(ctx, before, 2))
            stale = rust.heif_rs_context_remove_metadata(ctx, before, 3)
            require((stale.code, stale.sub) == (5, 2000), "stale mutation")
            ok(rust.heif_context_write_to_file(ctx, os.fsencode(output)))
            result = output.read_bytes()
            # Retry the rejected operation with a fresh owner. Both earlier
            # handles must keep their original, distinct metadata views.
            middle = c.c_void_p()
            ok(rust.heif_context_get_primary_image_handle(ctx, c.byref(middle)))
            try:
                ok(rust.heif_rs_context_remove_metadata(ctx, middle, 3))
                ok(rust.heif_context_write_to_file(ctx, os.fsencode(output)))
                verify(rust, middle, keep)
                verify(rust, before, blocks)
            finally:
                rust.heif_image_handle_release(middle)
        final = output.read_bytes()
        with opened(rust, result, keep):
            require(encoded == template, "borrowed input changed")
            old = packets(encoded)
            old.pop(2)
            require(packets(result) == old, ("extent order changed", codec, local, layout))
            first_saved = storage(result, removed)
        with opened(rust, final, {}):
            old.pop(3)
            require(packets(final) == old, "image changed")
            total_saved = storage(final, both)
        batch.append((encoded, result, final, blocks))
        if len(batch) == 64:
            pool.submit(reference_batch, ref, batch).result()
            batch.clear()
        count = counts[category]
        count["layouts"] += 1
        count["repeated"] += int(layout[0] == layout[1] or layout[2] == layout[3])
        count["descending"] += int(layout[0][0] > layout[1][0] or layout[2][0] > layout[3][0])
        count["first_reclaimed"] += first_saved
        count["total_reclaimed"] += total_saved
        hashes[category].update(sha256(encoded).digest() + sha256(result).digest() + sha256(final).digest())
    if batch:
        pool.submit(reference_batch, ref, batch).result()
    for category in sorted(counts):
        yield dict(codec=codec, storage="idat" if local else "mdat", relation=category,
                   **counts[category], stale="5/2000", input_and_outputs_sha256=hashes[category].hexdigest())


def main():
    parser = ArgumentParser(description=__doc__)
    for name in ("original", "editable", "output"):
        parser.add_argument("--" + name, type=Path, required=True)
    args = parser.parse_args()
    require(not args.original.samefile(args.editable), "need two libraries")
    rust = library(args.editable, True)
    sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "p235"))
    rows = []
    with TemporaryDirectory() as tmp, ProcessPoolExecutor(1, mp_context=get_context("spawn")) as pool:
        os.environ.update(P235_REF=str(args.original.parent), P235_WORK=tmp, P235_REPORT=tmp)
        for codec, local in product(("heic", "avif"), (False, True)):
            groups = list(run(codec, local, Path(tmp) / "out.heif", args.original, rust, pool))
            require(len(groups) == 5 and sum(r["layouts"] for r in groups) == 10000, "layout coverage")
            rows.extend(groups)
            print(codec, "idat" if local else "mdat", "10000 layouts checked", flush=True)
    args.output.parent.mkdir(parents=True, exist_ok=True)
    with args.output.open("w", newline="") as f:
        w = csv.DictWriter(f, fieldnames=list(rows[0]), lineterminator="\n")
        w.writeheader()
        w.writerows(rows)


if __name__ == "__main__":
    main()
