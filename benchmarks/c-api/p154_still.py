# SPDX-License-Identifier: LGPL-3.0-or-later
"""Cross-read lossless JPEG 2000 and HTJ2K with the same C binary and native plugins."""
import argparse
import csv
import os
from pathlib import Path
import subprocess
import tempfile


def exercise(args, tmp):
    client = tmp / 'still'
    subprocess.run([
        'cc', '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror', '-Wno-unused-function', '-fPIC',
        f'-I{args.prefix}/include', Path(__file__).with_suffix('.c'), f'-L{args.prefix}/lib',
        '-lheif', '-ldl', '-o', client
    ], check=True)
    libs = {'original': args.original.resolve(strict=True), 'rust': args.rust.resolve(strict=True)}
    for name, path in libs.items():
        (tmp / name).mkdir()
        (tmp / name / 'libheif.so.1').symlink_to(path)

    def run(lib, op, file, codec, depth, mono):
        env = os.environ.copy()
        env['LIBHEIF_PLUGIN_PATH'] = str(args.modules.resolve(strict=True))
        env['LD_LIBRARY_PATH'] = os.pathsep.join(filter(None, (
            str(tmp / lib), env.get('LD_LIBRARY_PATH')
        )))
        subprocess.run([client, libs[lib], op, file, str(codec), str(depth), str(mono)],
                       env=env, check=True, timeout=30)

    for codec, fmt, decoders in [('jpeg2000', 7, ('openjpeg', 'ffmpeg')), ('htj2k', 10, ('openjpeg',))]:
        for depth in (8, 10, 12, 16):
            for mono, planes in [(1, 'mono'), (0, '444')]:
                for writer in libs:
                    file = tmp / f'{codec}-{depth}-{planes}-{writer}.heif'
                    run(writer, 'write', file, fmt, depth, mono)
                    for decoder in decoders:
                        for reader in libs:
                            run(reader, 'read', file, decoder, depth, mono)
                            yield [codec, depth, planes, writer, reader, decoder,
                                   file.stat().st_size, 64 * 64 * (1 if mono else 3), 'exact']


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for field in ('prefix', 'original', 'rust', 'modules', 'output'):
        parser.add_argument('--' + field, type=Path, required=True)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as root:
        rows = list(exercise(args, Path(root)))
    with args.output.open('w', newline='') as f:
        report = csv.writer(f, lineterminator='\n')
        report.writerow(['codec', 'depth', 'planes', 'writer', 'reader', 'decoder',
                         'bytes', 'samples', 'pixels'])
        report.writerows(rows)
    print(f'{len(rows)} reads, {sum(row[-2] for row in rows)} exact integer samples')


if __name__ == '__main__':
    main()
