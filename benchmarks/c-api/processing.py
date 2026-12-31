#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare regions, brand queries and display signalling using the same client binaries."""
import argparse
import csv
from hashlib import sha256
from io import StringIO
from pathlib import Path
from tempfile import TemporaryDirectory

from author import inspect, run
from compare import ROOT, TARGET, cases, require
from metadata_cases import boxes

SCENARIOS = 'plain early brand hdr late same repeat zero multi grid cpp'.split()
DISPLAY = 'codec case major compatible clli mdcv amve ndwt pasp read comparison bytes mdat_sha256 file_sha256'.split()


def save(args, name, header, rows):
    target = 'c-' + name + '.csv'
    path = args.work / target
    with path.open('w', newline='') as f:
        writer = csv.writer(f, lineterminator='\n')
        writer.writerow(header)
        writer.writerows(rows)
    doc = ROOT / 'docs' / target
    if args.check:
        # Codec builds may vary between hosts. Always compare both local writers byte for byte.
        def stable(p):
            with p.open() as src:
                return [row[:-3] if name == 'display' else row for row in csv.reader(src)]
        require(stable(doc) == stable(path), f'stale {doc}')
    else:
        doc.write_bytes(path.read_bytes())
    print(name, len(rows), 'matched', flush=True)


def compare_client(args, name, paths=()):
    outputs = [list(csv.reader(StringIO(run(args.work/name, lib, *paths).decode())))
               for lib in (args.original, args.rust)]
    for i, (left, right) in enumerate(zip(*outputs, strict=True)):
        require(left == right, f'{name} row {i}: {left} vs {right}')
    return outputs[0][0], outputs[0][1:]


def public(args):
    manifest = list(cases(args))
    for _, _, _, path, digest in manifest:
        require(sha256(path.read_bytes()).hexdigest() == digest, f'changed {path}')
    header, rows = compare_client(args, 'brands', [item[3] for item in manifest])
    table = [[fmt, source, name, digest, *data[1:]]
             for (fmt, source, name, _, digest), data in zip(manifest, rows, strict=True)]
    save(args, 'brands-public', ['format', 'source', 'path', 'sha256', *header[1:]], table)


def edit(args, folder, codec, extended):
    libraries = (args.original, args.rust)
    src = folder / f'original-plain.{codec}'
    edited = folder / f'edited.{codec}'
    before = src.read_bytes()
    original, rust = [run(args.work/'display', lib, codec, 'edit', edited, src)
                      for lib in libraries]
    require(src.read_bytes() == before, f'{codec}: input changed')
    if not extended:
        require(original == rust and original.endswith(b'rewrite,4/0\n'),
                f'{codec}: stock writer result: {original!r}, {rust!r}')
        return
    require(original.endswith(b'rewrite,4/0\n')
            and original.replace(b'rewrite,4/0\n', b'rewrite,0/0\n') == rust,
            f'{codec}: unexpected rewrite result: {original!r}, {rust!r}')
    top = dict(boxes(edited.read_bytes()))
    require(top[b'mdat'] == dict(boxes(before))[b'mdat'] and b'geo1' in top[b'ftyp'],
            f'{codec}: edited brands or media')
    for lib in libraries:
        require(run(args.work/'profiles', lib, edited) ==
                run(args.work/'profiles', lib, folder / f'original-late.{codec}'),
                f'{codec}: edited display properties')


def display(args, folder):
    result = []
    libraries = (args.original, args.rust)
    for codec in ('heic', 'avif'):
        for case in SCENARIOS:
            name = f'{case}.{codec}'
            client = args.work / ('display-cpp' if case == 'cpp' else 'display')
            writes = []
            for side, lib in zip(('original', 'rust'), libraries):
                path = folder / f'{side}-{name}'
                first, again = run(client, lib, codec, case, path).splitlines()
                require(first == again, f'{side} {name}: handle changed')
                reads = [(*inspect(args.work, reader, path), run(args.work/'profiles', reader, path))
                         for reader in libraries]
                require(reads[0] == reads[1], f'{side} {name}: C/C++ read mismatch')
                require(b' main ' in reads[0][2] and b'image-hdr,' in reads[0][3]
                        and b'error=' not in reads[0][2] and b'skipped' not in reads[0][3],
                        f'{side} {name}: failed to decode primary')
                writes.append((first, reads[0], path.read_bytes()))
            (handle, reads, data), (other, _, encoded) = writes
            require(handle == other, f'{name}: {handle} vs {other}')
            require(data == encoded, f'{name}: different encoded bytes')
            require(writes[0] == writes[1], f'{name}: inconsistent readback')
            top = dict(boxes(data))
            brands = top[b'ftyp'].decode('ascii')
            compatible = ' '.join(brands[i:i+4] for i in range(8, len(brands), 4))
            fields = next(line.split(',') for line in reads[-1].decode().splitlines()
                          if line.startswith('handle-hdr,'))
            result.append([codec, case, brands[:4], compatible, fields[4], fields[6], fields[9],
                           fields[11], fields[2], 'same', 'identical', len(data),
                           sha256(top[b'mdat']).hexdigest(), sha256(data).hexdigest()])
        edit(args, folder, codec, False)
    save(args, 'display', DISPLAY, result)


def main():
    parser = argparse.ArgumentParser()
    for key in ('work', 'original', 'rust'):
        parser.add_argument('--'+key, type=Path, required=True)
    parser.add_argument('--heic', type=Path, default=TARGET / 'heic-public/data')
    parser.add_argument('--avif', type=Path, default=TARGET / 'avif-iso/official')
    parser.add_argument('--public', action='store_true')
    parser.add_argument('--check', action='store_true')
    parser.add_argument('--samples', type=Path)
    parser.add_argument('--verify-writeback', action='store_true')
    args = parser.parse_args()
    if args.verify_writeback:
        with TemporaryDirectory(dir=args.work) as temp:
            for codec in ('heic', 'avif'):
                for case in ('plain', 'late'):
                    path = Path(temp) / f'original-{case}.{codec}'
                    run(args.work/'display', args.original, codec, case, path)
                edit(args, Path(temp), codec, True)
        print("Verified edited display properties and unchanged mdat on both readers")
        return
    for name in ('areas', 'brands'):
        save(args, name, *compare_client(args, name))
    if args.public:
        public(args)
    if args.samples:
        args.samples.mkdir(parents=True, exist_ok=True)
        display(args, args.samples)
    else:
        with TemporaryDirectory(dir=args.work) as temp:
            display(args, Path(temp))


if __name__ == '__main__':
    main()
