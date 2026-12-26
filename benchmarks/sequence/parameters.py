#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare libheif 1.23.7's public string parameter API and the Rust encoders."""
import argparse
from collections import Counter
from pathlib import Path
import os
import subprocess
from tempfile import TemporaryDirectory

from profiles import save
from interop import ROOT, require

BUILDS = {
    'jpeg': ('JPEG_WORK', 'jpeg'),
    'openjpeg': ('J2K_WORK', 'j2k'),
    'openjph': ('J2K_WORK', 'j2k'),
    'x264': ('AVC_WORK', 'avc'),
    'vvenc': ('VVC_WORK', 'vvc'),
    'uvg266': ('VVC_WORK', 'vvc'),
    'rav1e': ('ALT_WORK', 'alt-encoders'),
    'svt': ('ALT_WORK', 'alt-encoders'),
    'kvazaar': ('ALT_WORK', 'alt-encoders'),
    'uncompressed': ('UNCOMPRESSED_WORK', 'uncompressed'),
}


def run(work, plugin, mode, data='', *, rust=False, cwd=None, svt4=False, extended=False):
    env = os.environ.copy()
    program = work / ('parameter-worker' if rust else 'parameters-reference')
    args = [program, plugin, mode]
    if svt4:
        # Optional second pair built with SVT-AV1 4.x in an isolated prefix.
        args[0] = work / 'sv4' / program.name
        loader = env.get('SVT4_LOADER')
        env['LD_LIBRARY_PATH'] = env['SVT4_LIBRARY_PATH'] + ':' + env.get('LD_LIBRARY_PATH', '')
        if loader:
            args = [loader, '--library-path', env.pop('LD_LIBRARY_PATH'), *args]
    elif extended:
        if rust:
            args[1] = 'openjph-extended'
        else:
            lib = Path(env['OPENJPH_EXTENDED_LIB']).resolve()
            require((lib / 'libheif.so.1').is_file(), f'missing supplemental libheif in {lib}')
            env['LD_LIBRARY_PATH'] = str(lib) + ':' + env.get('LD_LIBRARY_PATH', '')
    elif not rust:
        key, default = BUILDS[plugin]
        lib = Path(env.get(key, ROOT / 'target' / default)).resolve() / 'oracle/libheif'
        require((lib / 'libheif.so').is_file(), f'missing plugin build {lib}')
        env['LD_LIBRARY_PATH'] = str(lib) + ':' + env.get('LD_LIBRARY_PATH', '')
    out = subprocess.run(args, input=data, text=True, capture_output=True, env=env, timeout=120, cwd=cwd)
    require(not out.returncode, f'{plugin} {mode}: {out.stderr[-500:]} {out.stdout[-200:]}')
    return [s.split('\t') for s in out.stdout.splitlines()]


def requests(plugin, schema):
    for name, kind, _, _, lower, upper, choices in schema:
        if kind == 'integer':
            if choices:
                values = [*choices.split(), '0', '3', '65']
            else:
                lo, hi = int(lower), int(upper)
                values = [str(i) for i in (lo, hi, (lo + hi) // 2, lo - 1, hi + 1)]
            values.extend(['  +2px', 'invalid'])
        elif kind == 'boolean':
            values = ['true', 'false', '1', '0', 'TRUE', 'yes', '2']
        elif name == 'tile_size':
            values = ['64,32', '128,128', '0,0', '64', '32,0']
        elif name == 'block_dimensions':
            values = ['32,32', '64,32', '64,64', '3,64', '128', '0,8']
        elif name == 'codestream_comment':
            values = ['P11', '', 'two words']
        elif name == 'interleave':
            values = ['planar', 'pixel', 'row', 'mixed', 'tile-component', '', 'invalid']
        else:
            values = [*choices.split(), 'invalid']
        for i, value in enumerate(values):
            yield int(i == 0), name, value
    if plugin == 'x264':
        for name, value in [('x264:qp', '0'), ('x264:qp', '17'), ('x264:ref', '2'),
                            ('x264:unknown-p11', '1')]:
            yield 1, name, value
        # A named setting may override a raw setting and vice versa. Setter
        # success does not imply a value is readable or valid at encode time.
        for series in (
            [('x264:qp', '17'), ('x264:qp', '0'), ('x264:qp', '17')],
            [('quality', '75'), ('x264:crf', '18'), ('quality', '64'), ('x264:crf', '20')],
            [('x264:ref', 'invalid'), ('x264:ref', '2'), ('lossless', 'true'), ('lossless', '0')],
        ):
            for i, (name, value) in enumerate(series):
                yield int(i == 0), name, value
    elif plugin == 'uncompressed':
        for name in ('Interleave', 'quality', 'lossless'):
            yield 1, name, '1'
    elif plugin == 'svt':
        for name, value in [('chroma', '420'), ('chroma', '444'), ('lossless', 'true'),
                            ('tune', 'iq'), ('tune', 'ms-ssim')]:
            if not any(row[0] == name and (not row[6] or value in row[6].split()) for row in schema):
                yield 1, name, value
        for i, (name, value) in enumerate([('qp', '18'), ('quality', '74'), ('qp', '64'),
                                          ('min-q', '41'), ('max-q', '9'), ('min-q', '0')]):
            yield int(i == 0), name, value
    elif plugin == 'openjph':
        for key, value in [('tlm_marker', 'true'), ('tilepart_division', 'both')]:
            if not any(row[0] == key for row in schema):
                yield 1, key, value
    yield 1, 'unknown-p11', '2'


def encoders(work, svt4, extended):
    inventory, rows = [], []
    variants = dict(svt4=svt4, extended=extended)
    plugins = ['svt'] if svt4 else ['openjph'] if extended else BUILDS
    for plugin in plugins:
        schema = run(work, plugin, 'list', **variants)
        if extended:
            require({'tlm_marker', 'tilepart_division'} <= {r[0] for r in schema}, 'OpenJPH macros disabled')
        if svt4:
            require(any(r[0] == 'tune' and 'ms-ssim' in r[6] for r in schema), 'expected SVT 4.x')
        require(schema and len({r[0] for r in schema}) == len(schema), plugin)
        inventory.extend([[plugin, *r] for r in schema])
        tests = list(requests(plugin, schema))
        data = ''.join(f'{new}\t{key}\t{value}\n' for new, key, value in tests)
        expected = run(work, plugin, 'replay', data, **variants)
        actual = run(work, plugin, 'replay', data, rust=True, **variants)
        require(len(tests) == len(expected) == len(actual), plugin)
        for test, ref, got in zip(tests, expected, actual, strict=True):
            require(len(ref) == 4, (plugin, ref))
            verdict = 'same' if got == ref else 'different'
            if verdict != 'same':
                print(plugin, test, ref, got, flush=True)
            rows.append([plugin, *test, *ref, verdict])
    return inventory, rows


def unci(work):
    expected = run(work, 'uncompressed', 'unci')
    actual = run(work, 'uncompressed', 'unci', rust=True)
    require(actual == expected and len(actual) == 27, 'versioned copy')
    copies = []
    for kind, values, base in [('parameters', range(3), 0), ('options', range(6, 10), 10)]:
        for i, (src, dst) in enumerate([('', ''), *((a, b) for a in values for b in values)]):
            copies.append([kind, src, dst, *actual[base+i], *(['']*3 if kind == 'options' else []), 'same'])
    cases = [(mode, 8, 1, method) for mode in [0, 1, 2, 5] for method in [0, 3, 4, 5]]
    cases += [(0, 7, 0, 4), (0, 8, 0, 0), (0, 8, 0, 4), (1, 7, 1, 0), (2, 7, 1, 4),
              (3, 8, 1, 0), (4, 8, 1, 0)]
    data = ''.join(f'case{i} {mode} {version} {prefer} {method}\n'
                   for i, (mode, version, prefer, method) in enumerate(cases))
    with TemporaryDirectory(dir=work) as tmp:
        original = run(work, 'uncompressed', 'items', data, cwd=tmp)
        rebuilt = run(work, 'uncompressed', 'items', data, rust=True, cwd=tmp)
        require(rebuilt == original and len(rebuilt) == len(cases), 'unci item status')
        files, items = [], []
        for i, ((name, status), (mode, version, prefer, method)) in enumerate(zip(original, cases, strict=True)):
            require(name == f'case{i}', name)
            invalid = mode in (3, 4) or (mode == 1 and version < 8)
            require(status == ('invalid' if invalid else 'ok'), name)
            w, h = (16, 8) if not mode else (32, 16)
            if not invalid:
                files.extend([f'{name}{ext}.heif {w} {h}\n' for ext in ['', '.rust']])
            items.append([mode, version, prefer, method, status, 'both-rejected' if invalid else 'exact'])
        result = run(work, 'uncompressed', 'verify', ''.join(files), cwd=tmp)
        require(result == [[f.split()[0], 'exact'] for f in files], 'unci native pixels')
    return copies, items


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('--work', type=Path, default=ROOT/'target/parameters')
    ap.add_argument('--check', action='store_true')
    variant = ap.add_mutually_exclusive_group()
    variant.add_argument('--openjph-extended', action='store_true', help='only check the macro-enabled OpenJPH pair')
    variant.add_argument('--svt4', action='store_true', help='only check the optional SVT 4.x pair')
    args = ap.parse_args()
    work = args.work.resolve()
    schema, rows = encoders(work, args.svt4, args.openjph_extended)
    prefix = 'svt4' if args.svt4 else 'openjph-extended' if args.openjph_extended else 'backend'
    save(work, prefix+'-parameters', 'encoder name type has_default initial minimum maximum choices', schema, args.check)
    save(work, prefix+'-values', 'encoder reset name input has_default before status after verdict', rows, args.check)
    print(len(schema), 'descriptors,', Counter(r[-1] for r in rows))
    require(all(r[-1] != 'different' for r in rows), 'parameter mismatch')
    if prefix == 'backend':
        copies, items = unci(work)
        save(work, 'unci-copy', 'structure source destination version width_or_short height_or_nested tile_width tile_height compression verdict', copies, args.check)
        save(work, 'unci-options', 'mode version prefer_short compression status pixels', items, args.check)
        print(len(copies), 'copy/default records,', Counter(r[-1] for r in items))


if __name__ == '__main__':
    main()
