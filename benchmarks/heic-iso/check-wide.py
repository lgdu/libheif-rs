#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check 10-bit HEVC grid photos without requiring a tone map. Untimed."""
import argparse
from contextlib import ExitStack
import csv
import ctypes as C
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryFile

import numpy as np
from run import EXE, HERE, libraries, sha


class Error(C.Structure):
    _fields_ = [('code', C.c_int), ('subcode', C.c_int), ('message', C.c_char_p)]


def grid_probe(directory, decoder):
    # Load the reference decoder first, including when a Rust SDK is on
    # the launcher library path. Both RGB workers run in separate processes.
    C.CDLL(str(decoder/'libde265.so.0'), mode=C.RTLD_GLOBAL)
    lib = C.CDLL(str(directory/'libheif.so.1'))

    def api(name, result, *args):
        fn = getattr(lib, 'heif_' + name)
        fn.restype = result
        fn.argtypes = list(args)
        return fn

    ptr = C.c_void_p
    new = api('context_alloc', ptr)
    read = api('context_read_from_file', Error, ptr, C.c_char_p, ptr)
    primary = api('context_get_primary_image_handle', Error, ptr, C.POINTER(ptr))
    width = api('image_handle_get_width', C.c_int, ptr)
    height = api('image_handle_get_height', C.c_int, ptr)
    depth = api('image_handle_get_luma_bits_per_pixel', C.c_int, ptr)
    item = api('image_handle_get_item_id', C.c_uint32, ptr)
    kind = api('item_get_item_type', C.c_uint32, ptr, C.c_uint32)
    release = api('image_handle_release', None, ptr)
    free = api('context_free', None, ptr)

    def probe(path):
        ctx = new()
        obj = ptr()
        if not ctx:
            raise MemoryError('context allocation failed')
        try:
            if read(ctx, bytes(path), None).code or primary(ctx, C.byref(obj)).code:
                raise ValueError('unreadable primary')
            if kind(ctx, item(obj)) != int.from_bytes(b'grid', 'big'):
                raise ValueError('non-grid primary')
            w, h = width(obj), height(obj)
            if depth(obj) != 10 or min(w, h) <= 0 or w*h > 142606336:
                raise ValueError('unexpected depth or dimensions')
            return w, h
        finally:
            if obj:
                release(obj)
            free(ctx)

    return probe


def compare(path, w, h, original, candidate):
    size = w*h*6
    with ExitStack() as stack:
        files = []
        for group, workers, env in [('A', 1, original), ('D', 1, candidate), ('D', 4, candidate)]:
            out = stack.enter_context(TemporaryFile(dir=HERE))
            files.append(out)
            with path.open('rb') as f:
                result = subprocess.run([EXE[group], str(workers), 'rgb'], stdin=f, stdout=out,
                                        env=env, stderr=subprocess.PIPE, timeout=120)
            if result.returncode or out.tell() != size:
                raise ValueError(f'{group}{workers} decode or size mismatch')
            out.seek(0)
        equal = [True, True, True]
        changed = error = 0
        lo, hi = 1024, 0
        for _ in range(0, size, 6*131072):
            a, d, p = [np.frombuffer(f.read(6*131072), dtype='<u2') for f in files]
            lo, hi = min(lo, int(a.min())), max(hi, int(a.max()))
            changed += int(np.any(((a != d) | (a != p)).reshape(-1, 3), axis=1).sum())
            for j, (u, v) in enumerate([(a, d), (a, p), (d, p)]):
                if not np.array_equal(u, v):
                    equal[j] = False
                    error = max(error, int(np.abs(u.astype(np.int32) - v).max()))
        return dict(width=w, height=h, depth=10, pixels=w*h, channels=w*h*3, bytes=size,
                    min_code=lo, max_code=hi, reference_vs_1=equal[0], reference_vs_4=equal[1],
                    one_vs_four=equal[2], different_pixels=changed, max_code_error=error,
                    error='' if all(equal) and hi <= 1023 else 'invalid or different codes')


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--upstream', type=Path, default=HERE.parent/'de265-compare/upstream')
    p.add_argument('--sdk', type=Path, default=HERE.parents[2]/'libde265-rs/target/de265/lib')
    p.add_argument('--turbo', type=Path, default=os.environ.get('TURBO_DIR'))
    p.add_argument('--photos', type=Path, nargs='+', required=True)
    p.add_argument('--output', type=Path, required=True)
    args = p.parse_args()
    os.umask(0o077)
    heif = args.upstream/'checkout/target/libheif-bench/install/lib'
    decoder = args.upstream/'de265-install/lib'
    original, a = libraries(EXE['A'], decoder, heif, args.turbo)
    candidate, d = libraries(EXE['D'], args.sdk, None, args.turbo)
    if a['decoder'] == d['decoder']:
        p.error('expected independent decoders')
    probe = grid_probe(heif, decoder)
    fields = ['name', 'width', 'height', 'depth', 'pixels', 'channels', 'bytes', 'min_code',
              'max_code', 'reference_vs_1', 'reference_vs_4', 'one_vs_four', 'different_pixels',
              'max_code_error', 'error']
    failed = 0
    seen = set()
    with args.output.open('x', newline='') as f:
        writer = csv.DictWriter(f, fieldnames=fields)
        writer.writeheader()
        for i, path in enumerate(args.photos, 1):
            row = dict(name=f'D{i:02}')
            try:
                digest = sha(path)
                if digest in seen:
                    raise ValueError('duplicate input')
                seen.add(digest)
                row.update(compare(path, *probe(path), original, candidate))
                if digest != sha(path):
                    raise ValueError('input changed')
            except ValueError as exc:
                row['error'] = str(exc)
            except subprocess.TimeoutExpired:
                row['error'] = 'timeout'
            writer.writerow(row)
            f.flush()
            failed += bool(row['error'])
    print(f'{len(args.photos)-failed}/{len(args.photos)} RGB10 grids verified')
    return int(bool(failed))


if __name__ == '__main__':
    raise SystemExit(main())
