#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Relink a private plugin control without changing the installed libheif reference."""
import json
from pathlib import Path
import shlex
import subprocess
import sys


def build_extra(build, output, mode='openjph'):
    if mode == 'openjph':
        subprocess.run(['pkg-config', '--exact-version=0.21.2', 'openjph'], check=True)
        source = 'encoder_openjph.cc'
    elif mode == 'scalar':
        subprocess.run(['pkg-config', '--exact-version=3.3.0', 'libvvdec'], check=True)
        source = 'decoder_vvdec.cc'
    else:
        raise ValueError(mode)
    output.mkdir(exist_ok=True)
    entry = next(x for x in json.loads((build / 'compile_commands.json').read_text())
                 if x['file'].endswith('/plugins/' + source))
    command = shlex.split(entry['command'])
    obj = str(output / (source + '.o'))
    command[command.index('-o') + 1] = obj
    if mode == 'openjph':
        command[1:1] = ['-DOPENJPH_MAJOR_VERSION=0', '-DOPENJPH_MINOR_VERSION=21']
    else:
        # Vary just the SIMD setting. The original default-dispatch binary
        # is always exercised alongside this control, never overwritten.
        original = Path(entry['file'])
        text = original.read_text()
        init = 'vvdec_params_default(&params);'
        if text.count(init) != 1:
            raise ValueError('unknown VVdeC initialization')
        copy = output / source
        copy.write_text(text.replace(init, init + '\n  params.simd = VVDEC_SIMD_SCALAR;'))
        command[command.index(str(original))] = str(copy)
        command[1:1] = ['-iquote', str(original.parent)]
    subprocess.run(command, cwd=entry['directory'], check=True)
    lib = build / 'libheif'
    link = shlex.split((lib / 'CMakeFiles/heif.dir/link.txt').read_text())
    link = [q for q in link if not q.startswith('-Wl,--dependency-file=')]
    link[link.index('-o') + 1] = str(output / 'libheif.so.1')
    link[link.index(f'CMakeFiles/heif.dir/plugins/{source}.o')] = obj
    subprocess.run(link, cwd=lib, check=True)
    alias = output / 'libheif.so'
    if not alias.exists():
        alias.symlink_to('libheif.so.1')


if __name__ == '__main__':
    build_extra(Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve(), *sys.argv[3:])
