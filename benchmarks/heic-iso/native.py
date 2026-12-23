#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Run one ISO BT.2020 cohort on native Linux with one and two or four CPU budgets."""
import argparse
import json
import os
from pathlib import Path
import platform
import subprocess
import sys

from audit import audit, read
from run import EXE, HERE, LAUNCHER, SIGNALS, output_signal, sha


def host(arch, cpus):
    """Catch foreign workers (including transparent binfmt handlers) before timing."""
    if sys.platform != 'linux' or platform.machine() != arch:
        raise ValueError(f'expected a native Linux {arch} system')
    if not cpus <= os.sched_getaffinity(0):
        raise ValueError('select logical CPUs available to this process')
    machine, flag = {'aarch64': (183, 'asimd'), 'x86_64': (62, 'avx2')}[arch]
    for exe in (Path('/proc/self/exe'), LAUNCHER, *EXE.values()):
        with exe.open('rb') as f:
            header = f.read(20)
        if header[:6] != b'\x7fELF\x02\x01' or int.from_bytes(header[18:20], 'little') != machine:
            raise ValueError(f'expected a little-endian {arch} ELF executable for {exe.name}')
    features = {}
    for record in Path('/proc/cpuinfo').read_text().strip().split('\n\n'):
        fields = {k.strip(): v.strip() for k, v in
                  (line.split(':', 1) for line in record.splitlines() if ':' in line)}
        if fields.get('processor', '').isdigit():
            cpu = int(fields['processor'])
            if cpu in cpus:
                features[cpu] = fields.get('Features', fields.get('flags', '')).split()
    if set(features) != cpus or not all(flag in flags for flags in features.values()):
        raise ValueError(f'expected {flag} on every selected CPU in /proc/cpuinfo')
    thp = Path('/sys/kernel/mm/transparent_hugepage/enabled')
    return dict(arch=arch, kernel=platform.release(), feature=flag,
                page_bytes=os.sysconf('SC_PAGE_SIZE'),
                transparent_hugepage=thp.read_text().strip() if thp.exists() else None)


def validate_controls(rows, hdr10=False):
    # Anonymous records in CLI order. The 10-bit set pairs PQ and HLG,
    # first in the base primaries and then in the alternate primaries.
    if hdr10:
        controls = [(1920, 1080, transfer, use_base)
                    for use_base in (True, False) for transfer in (16, 18)]
    else:
        controls = [(1760, 990, 13, True), (1920, 1080, 16, True),
                    (1920, 1080, 13, False), (1760, 990, 16, False)]
    for row, (mw, mh, transfer, use_base) in zip(rows, controls, strict=True):
        reverse = transfer in (16, 18)
        expected = dict(depth=10 if hdr10 else 8, map_channels=3, width=3840, height=2160,
                        map_width=mw, map_height=mh, scale=0 if mw == 1760 else 2, base_transfer=transfer,
                        use_base_colour_space=int(use_base), alternate_primaries=2 if use_base else 12)
        if (any(int(row[k]) != value for k, value in expected.items())
                or float(row['output_stops']) != 1
                or row['source_primaries'] != ('Bt2020' if reverse else 'Srgb')
                or float(row['base_stops']) != (2 if reverse else 0)
                or float(row['alt_stops']) != (0 if reverse else 2.300448)
                or any(float(row['gamma'+s]) != 1 for s in ('', '_g', '_b'))):
            raise ValueError(f"{row['name']} outside requested ISO controls")


def validate(folder, arch, cpus, count, channels, controls=False, hdr10=False, signal='linear'):
    """Require every input to exercise the requested cross-gamut path."""
    meta = json.loads((folder/'metadata.json').read_text())
    expected = dict(arch=arch, cpus=cpus, requested=count, accepted=count,
                    measurements=24*count, mode='iso', runs=12, warmup=2,
                    output_primaries='Bt2020', display_headroom_stops=1)
    for key, value in expected.items():
        if meta.get(key) != value:
            raise ValueError(f'{folder.name} unexpected {key}')
    if meta.get('signal', 'linear') != signal:
        raise ValueError('unexpected signal')
    output_signal(meta, signal)
    rows = read(folder/'pixels.csv')
    if len(rows) != count:
        raise ValueError('missing pixel checks')
    for row in rows:
        output_signal(row, signal)
    if controls or hdr10:
        validate_controls(rows, hdr10)
    else:
        for row in rows:
            if (int(row['map_channels']) != channels or float(row['output_stops']) != 1
                    or row['source_primaries'] not in ('Srgb', 'DisplayP3')):
                raise ValueError(f"{row['name']} outside requested ISO cohort")
    audit(folder)
    return rows, meta['links'], meta['launcher'], meta['driver']


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--arch', choices=('aarch64', 'x86_64'), required=True)
    p.add_argument('--channels', type=int, choices=(1, 3), required=True)
    p.add_argument('--signal', choices=SIGNALS, default='linear')
    cohort = p.add_mutually_exclusive_group()
    cohort.add_argument('--controls', action='store_true',
                        help='require four synthetic controls in order F01 R01 G01 X01')
    cohort.add_argument('--hdr10', action='store_true',
                        help='require four 10-bit controls in order Q01 L01 Q02 L02')
    p.add_argument('--single-cpu', type=int, required=True)
    p.add_argument('--parallel-cpus', required=True, help='two or four comma-separated logical CPU IDs')
    p.add_argument('--sdk', type=Path)
    p.add_argument('--upstream', type=Path)
    p.add_argument('--output', type=Path, required=True)
    p.add_argument('--photos', type=Path, nargs='+', required=True)
    args = p.parse_args()
    os.umask(0o077)
    if not __debug__:
        p.error('audit.py requires Python assertions')
    if (args.controls or args.hdr10) and (args.channels != 3 or len(args.photos) != 4):
        p.error('synthetic controls require --channels 3 and four inputs')
    try:
        parallel = sorted(int(i) for i in args.parallel_cpus.split(','))
        if len(parallel) not in (2, 4) or len(set(parallel)) != len(parallel):
            raise ValueError('select two or four distinct CPUs')
        info = host(args.arch, set(parallel) | {args.single_cpu})
    except ValueError as e:
        p.error(str(e))
    out = args.output
    out.mkdir(parents=True, exist_ok=False)
    sdk = ['--sdk', args.sdk] if args.sdk else []
    upstream = ['--upstream', args.upstream] if args.upstream else []
    # File names and input digests stay local to this process.
    inputs = [sha(path) for path in args.photos]
    if len(set(inputs)) != len(inputs):
        p.error('duplicate input')
    first = None
    for mode, cpus in [('single', [args.single_cpu]), ('parallel', parallel)]:
        flags = ['--parallel'] if len(cpus) > 1 else []
        subprocess.run([sys.executable, HERE/'run.py', '--display-bt2020', '--runs', '12',
                        '--signal', args.signal,
                        *sdk, *upstream, *flags, '--cpu', ','.join(map(str, cpus)),
                        '--output', out/mode, '--photos', *args.photos], check=True)
        result = validate(out/mode, args.arch, cpus, len(inputs), args.channels,
                          args.controls, args.hdr10, args.signal)
        if first is not None and first != result:
            raise ValueError('pixel checks, workers or libraries changed across modes')
        first = result
        if inputs != [sha(path) for path in args.photos]:
            raise ValueError('input changed across modes')
    for name in ('threads', 'check-reference', 'highlights'):
        flags = ['--workers', str(len(parallel))] if name == 'threads' else []
        with (out/(name + '.csv')).open('w') as f:
            subprocess.run([sys.executable, HERE/(name + '.py'), *sdk, *flags,
                            '--signal', args.signal, '--pixels',
                            out/'single'/'pixels.csv', *args.photos], stdout=f, check=True)
    if inputs != [sha(path) for path in args.photos]:
        raise ValueError('input changed during validation')
    info.update(channels=args.channels, signal=args.signal, single_cpu=args.single_cpu, parallel_cpus=parallel,
                images=len(inputs), measurements=48*len(inputs))
    if args.controls:
        info['synthetic_controls'] = ['F01', 'R01', 'G01', 'X01']
    if args.hdr10:
        info['synthetic_controls'] = ['Q01', 'L01', 'Q02', 'L02']
    (out/'host.json').write_text(json.dumps(info, indent=2) + '\n')


if __name__ == '__main__':
    main()
