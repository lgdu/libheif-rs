#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Package a verified decoder together with the exact source used to rebuild it."""

import argparse
from hashlib import sha256
import io
import os
from pathlib import Path
import subprocess
import tarfile
import tempfile
import zipfile

ROOT = Path(__file__).resolve().parents[2]
BUILD = 'benchmarks/sequence/build-web-software.sh'
DE265 = 'a41c473ed8d1bc76129a64f41fc9068251f5974214fe7a77a97cf99e0cc0bd4c'
REBUILD = """# Rebuild the HEIC software decoder

Use Linux, Bash, Rust 1.85.0 and the wasm32-unknown-unknown standard library.
Run the following commands from the extracted development archive.

```sh
sha256sum -c SHA256SUMS
tar xzf source/libheif-rs.tar.gz
export RUSTUP_TOOLCHAIN=1.85.0
export DE265_RS_SOURCE_ARCHIVE="$PWD/source/libde265-rs-0.1.2.tar.gz"
export WEB_WORK="$PWD/rebuilt"
bash libheif-rs/benchmarks/sequence/build-web-software.sh
cmp heif_software.wasm rebuilt/heif_software.wasm
cmp webcodecs.mjs rebuilt/webcodecs.mjs
```

The public sample suite uses additional files from the full project.
"""


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--commit', default='HEAD')
    parser.add_argument('--verified', required=True, type=Path, help='tested Wasm and JS directory')
    parser.add_argument('--de265', type=Path, required=True, help='v0.1.2 release source tarball')
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--guide', type=Path,
                        help='standalone usage guide when packaging a build preceding its report')
    args = parser.parse_args()

    def git(*cmd):
        return subprocess.check_output(['git', *cmd], cwd=ROOT)

    ref = git('rev-parse', '--verify', '--end-of-options', args.commit + '^{commit}').decode().strip()
    archive = args.de265.read_bytes()
    if sha256(archive).hexdigest() != DE265:
        raise ValueError('expected the verified libde265-rs v0.1.2 release source')
    source = git('archive', '--format=tar.gz', '--prefix=libheif-rs/', ref, 'Cargo.toml',
                 'Cargo.lock', 'LICENSE', 'COPYING', 'crates', BUILD)
    files = {'source/libheif-rs.tar.gz': source, 'source/libde265-rs-0.1.2.tar.gz': archive,
             'COMMIT': (ref + '\n').encode(), 'BUILD.md': REBUILD.encode()}
    with tarfile.open(fileobj=io.BytesIO(archive)) as tar:
        for name in ['NOTICE', 'COPYING']:
            files['libde265-rs/' + name] = tar.extractfile('libde265-rs-0.1.2/' + name).read()
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        with tarfile.open(fileobj=io.BytesIO(source)) as tar:
            tar.extractall(root, filter='data')
        for name in ['LICENSE', 'COPYING']:
            files[name] = (root / 'libheif-rs' / name).read_bytes()
        src = root / 'decoder.tar.gz'
        src.write_bytes(archive)
        subprocess.run(['bash', root / 'libheif-rs' / BUILD],
                       env=dict(os.environ, RUSTUP_TOOLCHAIN='1.85.0',
                                DE265_RS_SOURCE_ARCHIVE=str(src), WEB_WORK=tmp), check=True)
        for name in ('webcodecs.mjs', 'heif_software.wasm'):
            files[name] = (root / name).read_bytes()
            if files[name] != (args.verified / name).read_bytes():
                raise ValueError(f'committed {name} differs from the tested module')
    base = f'https://github.com/lgdu/libheif-rs/blob/{ref}/'
    if args.guide:
        files['README.zh-CN.md'] = args.guide.read_bytes()
    else:
        readme = git('show', ref + ':docs/p163-web.zh-CN.md').decode()
        files['README.zh-CN.md'] = (readme.replace('](../', '](' + base)
                                    .replace('](p16/', '](' + base + 'docs/p16/')
                                    .replace('](p15/', '](' + base + 'docs/p15/')
                                    .replace('](p158-', '](' + base + 'docs/p158-')).encode()
    files['SHA256SUMS'] = ''.join(f'{sha256(v).hexdigest()}  {k}\n'
                                 for k, v in sorted(files.items())).encode()
    with zipfile.ZipFile(args.output, 'w') as out:
        for name, data in sorted(files.items()):
            out.writestr(zipfile.ZipInfo(name), data, compress_type=zipfile.ZIP_DEFLATED)
    with zipfile.ZipFile(args.output) as out:
        if out.testzip() or {k: out.read(k) for k in out.namelist()} != files:
            raise ValueError('archive verification failed')
    print(sha256(args.output.read_bytes()).hexdigest(), args.output)


if __name__ == '__main__':
    main()
