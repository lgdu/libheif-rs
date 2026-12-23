#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check HEIF display properties and decoded mastering values against libheif 1.23.7."""
import argparse
import json
import os
from pathlib import Path
from struct import pack
import subprocess as sp
from tempfile import TemporaryDirectory

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]


def box(kind, *parts):
    return pack('>I4s', 8 + sum(map(len, parts)), kind) + b''.join(parts)


def fixture(props):
    # idat-relative media placeholder. Neither worker invokes an image decoder.
    ftyp = box(b'ftyp', b'avif\0\0\0\0avifmif1')
    hdlr = box(b'hdlr', bytes(8), b'pict', bytes(13))
    pitm = box(b'pitm', pack('>IH', 0, 1))
    infe = box(b'infe', pack('>IHH', 2 << 24, 1, 0), b'av01\0')
    iinf = box(b'iinf', pack('>IH', 0, 1), infe)
    iloc = box(b'iloc', pack('>I6H2I', 1 << 24, 0x4400, 1, 1, 1, 0, 1, 0, 1))
    ispe = box(b'ispe', pack('>III', 0, 64, 64))
    av1c = box(b'av1C', bytes([0x81, 0, 0x0c, 0]))
    ipco = box(b'ipco', ispe, av1c, *props)
    ipma = box(b'ipma', pack('>IIHB', 0, 1, 1, len(props)+2),
               bytes([1, 0x82]), bytes(range(3, 3+len(props))))
    return ftyp + box(b'meta', bytes(4), hdlr, pitm, iloc, iinf,
                      box(b'iprp', ipco, ipma), box(b'idat', bytes(1)))


def build(prefix, work):
    msgs = sp.check_output(['cargo', 'build', '-p', 'heif-core', '--locked', '--offline',
                            '--message-format=json'], cwd=ROOT)
    lib, = [f for x in map(json.loads, msgs.splitlines())
            if x.get('target', {}).get('name') == 'heif_core'
            for f in x['filenames'] if f.endswith('.rlib')]
    sp.run(['rustc', '--edition=2024', '-Dwarnings', '--extern', 'heif_core='+lib,
            HERE/'read.rs', '-o', work/'rust'], check=True)
    sp.run([os.environ.get('CXX', 'c++'), '-std=c++17', '-Wall', '-Wextra', '-O2',
            '-I', prefix/'include', HERE/'reference.cc', '-L', prefix/'lib', '-lheif',
            '-o', work/'reference'], check=True)


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('--prefix', type=Path, default=ROOT/'target/libheif-bench/install')
    cli.add_argument('--photos', type=Path, nargs='+', default=[])
    args = cli.parse_args()
    prefix = args.prefix.resolve()
    target = ROOT/'target'
    target.mkdir(exist_ok=True)
    with TemporaryDirectory(dir=target) as work:
        work = Path(work)
        build(prefix, work)
        env = os.environ.copy()
        env['LD_LIBRARY_PATH'] = os.pathsep.join(filter(None, (
            str(prefix/'lib'), env.get('LD_LIBRARY_PATH'))))

        def compare(label, data=None):
            result = []
            for binary in ['reference', 'rust']:
                extra = ['vectors'] if data is None else []
                p = sp.run([work/binary, *extra], input=data, env=env, stdout=sp.PIPE)
                if p.returncode:
                    raise SystemExit(f'{label} failed in {binary}')
                result.append(p.stdout)
            a, b = result
            if a != b or not a:
                raise SystemExit(f'{label} mismatch')
            return a

        if len(compare('normalization')) != 65536 * 48:
            raise SystemExit('unexpected normalized output size')
        print('65536 mastering display vectors matched')
        clli = box(b'clli', pack('>HH', 1000, 400))
        mdcv = box(b'mdcv', pack('>8H2I', 13250, 34500, 7500, 3000, 34000, 16000,
                                15635, 16450, 10_000_000, 50))
        groups = [[], [clli], [mdcv], [mdcv, clli],
                  [box(b'clli', bytes(4)), box(b'mdcv', bytes(24))],
                  [box(b'clli', bytes([255])*4), box(b'mdcv', bytes([255])*24)]]
        for i, props in enumerate(groups, 1):
            compare(f'fixture {i}', fixture(props))
        print(f'{len(groups)} synthetic primary metadata checks matched')
        for i, path in enumerate(args.photos, 1):
            try:
                data = path.read_bytes()
            except OSError:
                raise SystemExit(f'cannot read image {i}') from None
            fields = compare(f'image {i}', data).split()
            print(f'image {i} matched, clli={int(fields[0])} mdcv={int(fields[1])}')


if __name__ == '__main__':
    main()
