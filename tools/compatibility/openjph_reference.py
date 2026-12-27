#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Relink a private 0.21 reference with libheif's version-gated OpenJPH controls."""
import json
from pathlib import Path
import shlex
import subprocess
import sys


def build_extra(build, output):
    subprocess.run(['pkg-config', '--exact-version=0.21.2', 'openjph'], check=True)
    output.mkdir(exist_ok=True)
    entry = next(x for x in json.loads((build / 'compile_commands.json').read_text())
                 if x['file'].endswith('/plugins/encoder_openjph.cc'))
    command = shlex.split(entry['command'])
    obj = str(output / 'encoder_openjph.cc.o')
    command[command.index('-o') + 1] = obj
    command[1:1] = ['-DOPENJPH_MAJOR_VERSION=0', '-DOPENJPH_MINOR_VERSION=21']
    subprocess.run(command, cwd=entry['directory'], check=True)
    lib = build / 'libheif'
    link = shlex.split((lib / 'CMakeFiles/heif.dir/link.txt').read_text())
    link = [q for q in link if not q.startswith('-Wl,--dependency-file=')]
    link[link.index('-o') + 1] = str(output / 'libheif.so.1')
    link[link.index('CMakeFiles/heif.dir/plugins/encoder_openjph.cc.o')] = obj
    subprocess.run(link, cwd=lib, check=True)
    alias = output / 'libheif.so'
    if not alias.exists():
        alias.symlink_to('libheif.so.1')


if __name__ == '__main__':
    build_extra(Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve())
