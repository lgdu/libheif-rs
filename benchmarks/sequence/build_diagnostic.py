#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Build a separate libheif 1.23.7 reader to isolate the second picture release.

Only the plugin copy in target/sequence-diagnostic changes. The reference
worker and the upstream sources, objects and installation are untouched.
"""
import json
import os
from pathlib import Path
import shlex
import subprocess

HERE = Path(__file__).resolve().parent
TARGET = HERE.parents[1] / 'target'
REF = TARGET / 'libheif-bench'
OUT = TARGET / 'sequence-diagnostic'


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    objects = []
    source = REF / 'libheif-1.23.7/libheif/plugins/decoder_libde265.cc'
    copy = OUT / source.name
    entries = json.loads((REF / 'build/compile_commands.json').read_text())
    for entry in entries:
        cmd = shlex.split(entry['command'])
        obj = Path(entry['directory']) / cmd[cmd.index('-o') + 1]
        if 'heif.dir' not in obj.parts:
            continue
        if Path(entry['file']).resolve() == source:
            body = source.read_text()
            old = 'const de265_image* image = de265_get_next_picture(decoder->ctx);'
            if body.count(old) != 1:
                raise ValueError('unexpected libheif decoder plugin')
            copy.write_text(body.replace(old, old.replace('de265_get_next', 'de265_peek_next')))
            obj = copy.with_suffix('.o')
            cmd[cmd.index('-o') + 1] = str(obj)
            cmd[cmd.index(entry['file'])] = str(copy)
            subprocess.run([*cmd, '-iquote', source.parent], cwd=entry['directory'], check=True)
        objects.append(obj)
    if objects.count(copy.with_suffix('.o')) != 1:
        raise ValueError('expected libde265 built in to libheif 1.23.7')
    cxx = os.environ.get('CXX', 'c++')
    libs = shlex.split(subprocess.check_output(
        ['pkg-config', '--libs', 'x265', 'libde265', 'aom', 'dav1d'], text=True))
    subprocess.run([cxx, '-shared', '-Wl,-z,defs', '-Wl,-soname,libheif-peek.so', *objects,
                    *libs, '-o', OUT / 'libheif-peek.so'], check=True)
    subprocess.run([cxx, '-std=c++17', '-O2', '-I', REF / 'install/include', HERE / 'reference.cc',
                    '-L', OUT, '-Wl,-rpath,$ORIGIN', '-Wl,-rpath-link,' + os.environ.get('LD_LIBRARY_PATH', '.'),
                    '-lheif-peek', '-o', OUT / 'read-peek'], check=True)
    print(OUT / 'read-peek')


if __name__ == '__main__':
    main()
