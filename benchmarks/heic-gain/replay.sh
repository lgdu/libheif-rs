#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Run against a local, trusted CMake Unix Makefiles build of libheif.
# Relink in a temporary directory. Do not overwrite timed binaries.
set -euo pipefail
umask 077
here=$(cd "$(dirname "$0")" && pwd -P)
: "$UPSTREAM" "$GAIN_WORK" "$SDK" "$LD_LIBRARY_PATH"
[[ $(uname -m) = x86_64 ]] && grep -qw fma /proc/cpuinfo || { echo 'x86-64 with FMA required' >&2; exit 1; }
export UPSTREAM GAIN_WORK
python3 - "$here" "$SDK" "$@" <<'PYTHON'
from pathlib import Path
import os, re, shlex, subprocess, sys, tempfile

up = Path(os.environ['UPSTREAM']).resolve()/'checkout/target/libheif-bench'
work = Path(os.environ['GAIN_WORK']).resolve()
build = up/'build/libheif'
objects = build/'CMakeFiles/heif.dir'
flags = (objects/'flags.make').read_text()
args = shlex.split(' '.join(re.findall('^CXX_[A-Z]+ = (.*)$', flags, re.M)))
source = up/'libheif-1.23.7/libheif/color-conversion/rgb2yuv.cc'
for contract in ['fast', 'off']:
    out = work/('replay-'+contract)
    with tempfile.TemporaryDirectory(dir=work) as tmp:
        obj = Path(tmp)/'rgb.o'
        cmd = ['c++', *args, '-mfma', '-ffp-contract='+contract, '-c', source, '-o', obj]
        subprocess.run(cmd, cwd=build, check=True)
        asm = subprocess.check_output(['objdump', '-d', obj], text=True)
        print(contract, 'vfmadd instructions', asm.count('vfmadd'), flush=True)
        link = shlex.split((objects/'link.txt').read_text())
        link = [v for v in link if not v.startswith('-Wl,--dependency-file')]
        link[link.index('-o')+1] = str(Path(tmp)/'libheif.so.1')
        link[link.index('CMakeFiles/heif.dir/color-conversion/rgb2yuv.cc.o')] = str(obj)
        subprocess.run(link, cwd=build, check=True)
        env = dict(os.environ, LD_LIBRARY_PATH=tmp+':'+os.environ['LD_LIBRARY_PATH'])
        verify = [sys.executable, Path(sys.argv[1])/'replay.py', '--sdk', sys.argv[2],
                  '--work', work, '--output', out, *sys.argv[3:]]
        subprocess.run(verify, env=env, check=True)
PYTHON
