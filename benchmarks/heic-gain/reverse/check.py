# SPDX-License-Identifier: LGPL-3.0-or-later
"""Cross-decode synthetic 10-bit reverse gain maps. Run under taskset."""
import argparse
import csv
from itertools import product
import json
import math
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile


def command(cmd, *, stdin=None, sdk=None):
    env = os.environ.copy()
    if sdk:
        env['LD_LIBRARY_PATH'] = str(sdk) + os.pathsep + env.get('LD_LIBRARY_PATH', '')
    run = subprocess.run(cmd, stdin=stdin, capture_output=True, env=env)
    if run.returncode:
        raise RuntimeError(f'{cmd}: {run.stderr.decode(errors="replace")}')
    return run.stdout, run.stderr


def require(ok, detail):
    if not ok:
        raise ValueError(detail)


def words(buf):
    return [x[0] for x in struct.iter_unpack('<H', buf)]


def probe(path, label):
    raw, _ = command(['ffprobe', '-loglevel', 'error', '-f', 'hevc', '-of', 'json',
                      '-show_streams', str(path)])
    stream, = json.loads(raw)['streams']
    fields = dict(width=192, height=128, pix_fmt='yuv420p10le', color_range='tv',
                  color_space='bt2020nc', color_primaries='bt2020',
                  color_transfer='smpte2084' if label == 'pq' else 'arib-std-b67')
    for key, value in fields.items():
        require(stream.get(key) == value, (key, stream, value))
    # Verify x265's actual profile_tier_level. Main 10 Intra is signalled
    # under the range-extension profile (idc 4), distinct from idc 2.
    units = path.read_bytes().split(b'\0\0\0\1')
    sps, = (unit for unit in units if unit and ((unit[0] >> 1) & 63) == 33)
    sps = sps.replace(b"\0\0\x03", b"\0\0")  # emulation prevention
    profile_idc = sps[3] & 31
    constraints = int.from_bytes(sps[8:10], 'big')
    # max_12bit, max_10bit, !max_8bit, max_422chroma, max_420chroma,
    # !max_monochrome, intra, one_picture_only.
    require(profile_idc == 4 and constraints & 0x0ff0 == 0x0db0,
            (profile_idc, hex(constraints)))
    return stream, profile_idc


def verify(args, directory, label, count, space):
    name = f'{label}-{count}-{space}'
    path = directory / f'{name}.heic'
    stream, profile_idc = probe(path.with_suffix('.hevc'), label)
    row = dict(name=name, bytes=path.stat().st_size, width=192, height=128,
               depth=10, transfer=label, channels=count, gain_space=space,
               base_stops=2, alternate_stops=0, alternate_primaries=12,
               base_quality=90, gain_lossless=True, profile=stream['profile'],
               profile_idc=profile_idc, pix_fmt=stream['pix_fmt'], vui=stream['color_transfer'])
    params = [-0.25, 2, 1, 0, 1/64, 0, 2.5, 1.25, 1/64, 0, -0.5, 1.75, 0.75, 1/32, 1/128]
    expected = [1, 4, 3, 2, 0, *params[:count*5], int(space == 'base'),
                2 if space == 'base' else 12, 16 if label == 'pq' else 18, 10]
    for mode in ('meta', 'rgb', 'map', 'hdr', 'display-hdr', 'pq-hdr', 'hlg-hdr'):
        outputs = []
        for worker, sdk in [('decode-original', None), ('decode-rust', args.sdk)]:
            with path.open('rb') as f:
                data, diag = command([args.bin / worker, '1', mode], stdin=f, sdk=sdk)
            if mode == 'meta':
                require(list(map(float, data.split())) == expected, (name, worker, data))
            elif mode == 'map':
                require(list(map(float, diag.splitlines()[-1].split())) == [96, 64, 1],
                        (name, worker, diag))
                require(data == (directory / f'{count}.gain').read_bytes(), (name, worker, mode))
            else:
                require(len(data) == 192 * 128 * 6, (name, worker, mode, len(data)))
            outputs.append(data)
        key = mode.replace('-', '_')
        if mode == 'meta' or mode == 'map':
            row[key + '_equal'] = True
            continue
        a, b = map(words, outputs)
        if mode in ('rgb', 'pq-hdr', 'hlg-hdr'):
            require(max(max(a), max(b)) <= 1023, (name, mode))
        row[key + '_different'] = sum(x != y for x, y in zip(a, b))
        row[key + '_max_error'] = max(abs(x-y) for x, y in zip(a, b))
        if mode == 'rgb':
            raw = words((directory / f'{label}.rgb').read_bytes())
            require(len(raw) == len(a), 'reference source length')
            delta = [abs(x-y) for x, y in zip(a, raw)]
            row['base_rgb10_mae'] = round(sum(delta) / len(delta), 6)
            row['base_rgb10_max'] = max(delta)
            row['base_rgb10_psnr'] = round(10 * math.log10(
                1023**2 * len(delta) / sum(d*d for d in delta)), 6)
    row['all_equal'] = not any(v for k, v in row.items() if k.endswith('_different'))
    return row


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--make', type=Path, default=Path('target/release/make-reverse'))
    parser.add_argument('--bin', type=Path, default=Path(os.environ.get('GAIN_WORK', '..'))/'bin')
    parser.add_argument('--sdk', type=Path, default=os.environ.get('SDK'))
    parser.add_argument('--output', type=Path, default=Path('reverse.csv'))
    args = parser.parse_args()
    if not args.sdk or not (args.sdk/'libde265.so.0').is_file():
        parser.error('supply the libde265-rs library directory via SDK or --sdk')
    with tempfile.TemporaryDirectory(dir=args.output.parent) as tmp:
        directory = Path(tmp)
        command([args.make, directory])
        rows = [verify(args, directory, *case) for case in product(
            ('pq', 'hlg'), (1, 3), ('base', 'alt'))]
    with args.output.open('w', newline='') as f:
        writer = csv.DictWriter(f, list(rows[0]), lineterminator='\n')
        writer.writeheader()
        writer.writerows(rows)
    print(f"{sum(r['all_equal'] for r in rows)}/8 exact")
    return int(not all(r['all_equal'] for r in rows))


if __name__ == '__main__':
    sys.exit(main())
