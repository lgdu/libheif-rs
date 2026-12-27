#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Record or check build inputs and rebuild a relocated Linux development SDK."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shlex
import subprocess as sp
from tempfile import TemporaryDirectory

TOOLS = ('build-essential', 'binutils', 'cmake', 'pkg-config', 'libaom-dev',
         'libdav1d-dev', 'libx265-dev', 'libnuma-dev', 'curl', 'git', 'python3')
ARCHIVES = {
    'libde265-1.1.3.tar.gz': '554228bd17788c99a7e63b37ab5634722190e6e2bf60c1dcb01cef328e133905',
    'libheif-1.23.7.tar.gz': 'f7483e818503ea6224c8863e4a56ac02c7089021a98472c811c12aa19faf2475',
}


def check(ok, why):
    if not ok:
        raise SystemExit(why)


def output(*args):
    return sp.check_output(args, text=True).strip()


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def package(path):
    path = str(Path(path).resolve(strict=True))
    for name in (path, path.removeprefix('/usr') if path.startswith('/usr/lib/') else '/usr' + path):
        p = sp.run(['dpkg-query', '-S', name], capture_output=True, text=True)
        if not p.returncode:
            return p.stdout.split(': ', 1)[0]
    raise SystemExit('missing package owner for ' + path)


def installed(arch):
    """Ignore foreign architectures and removed packages with residual metadata."""
    rows = output('dpkg-query', '-W', '-f=${binary:Package} ${Architecture} ${db:Status-Status} ${Version}\n')
    result = {}
    for line in rows.splitlines():
        fields = line.split()
        if len(fields) != 4 or fields[1] not in (arch, 'all') or fields[2] != 'installed':
            continue
        name, _, _, version = fields
        for alias in (name, name.split(':')[0]):
            result[alias] = (name, version)
    return result


def inputs(library):
    deps = set(TOOLS)
    for tool in ('cc', 'c++', 'ld', 'pkg-config'):
        deps.add(package(output('which', tool)))
    shared = {}
    for line in output('ldd', library).splitlines():
        check('not found' not in line, line)
        match = re.match(r'\s*(\S+) => (/.*) \(0x[0-9a-fA-F]+\)', line)
        if match:
            name, path = match.groups()
            if name == 'libde265.so.0':
                shared[name] = 'libde265-1.1.3.tar.gz'
            else:
                shared[name] = package(path)
                deps.add(shared[name])
    arch = output('dpkg', '--print-architecture')
    database = installed(arch)
    missing = deps - database.keys()
    check(not missing, 'missing SDK packages on ' + arch + ' ' + ', '.join(sorted(missing)))
    versions = {'='.join(database[name]) for name in deps}
    for lib, name in shared.items():
        if name not in ARCHIVES:
            shared[lib] = database[name][0]
    release = dict(line.split('=', 1) for line in Path('/etc/os-release').read_text().splitlines() if '=' in line)
    return dict(os=release['ID'], version=release['VERSION_ID'].strip('"'),
                arch=arch, rustc=output('rustc', '-vV'),
                cargo=output('cargo', '-V'), cargo_lock=sha(Path('Cargo.lock')), archives=ARCHIVES,
                apt=sorted(versions), shared=shared)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('action', choices=['record', 'apt', 'check', 'build', 'replay'])
    parser.add_argument('--sdk', type=Path, default=Path(__file__).resolve().parent)
    args = parser.parse_args()
    sdk = args.sdk.resolve()
    lock = sdk / 'packages.lock'
    lib = sdk / 'lib/libheif.so.1'
    if args.action == 'record':
        lock.write_text(json.dumps(inputs(lib), indent=2, sort_keys=True) + '\n')
        return
    expected = json.loads(lock.read_text())
    if args.action == 'apt':
        print(shlex.join(['apt-get', 'install', '--no-install-recommends', *expected['apt']]))
        return
    check(output('git', 'rev-parse', 'HEAD') == (sdk / 'COMMIT').read_text().strip(), 'wrong source checkout')
    check(expected['archives'] == ARCHIVES and expected['cargo_lock'] == sha(Path('Cargo.lock')), 'source lock')
    if args.action == 'build':
        check(not os.environ.get('C_API_WORK') and not Path('target/c-api').exists(), 'use a fresh checkout')
        sp.run(['bash', 'benchmarks/c-api/native.sh', 'reference'], check=True)
    work = Path(os.environ.get('C_API_WORK', 'target/c-api')).resolve()
    for archive, digest in ARCHIVES.items():
        folder = work if archive.startswith('libde265-') else Path('target/libheif-bench')
        check(sha(folder / archive) == digest, archive)
    de = work / 'de265/lib'
    os.environ.update(PKG_CONFIG_PATH=str(de / 'pkgconfig'), LIBRARY_PATH=str(de), LD_LIBRARY_PATH=str(de))
    check(output('pkg-config', '--modversion', 'libde265') == '1.1.3', 'libde265 version')
    actual = inputs(lib)
    check(actual == expected, 'different inputs ' + ', '.join(k for k in expected if expected[k] != actual.get(k)))
    if args.action == 'check':
        return
    with TemporaryDirectory(dir=work) as tmp:
        target = Path(tmp)
        sp.run(['cargo', 'build', '-p', 'heif-capi', '--locked', '--release', '--target-dir', tmp], check=True)
        rebuilt = target / 'release/libheif.so'
        check(inputs(rebuilt) == expected, 'rebuilt library dependencies')
        os.symlink(rebuilt, target / 'libheif.so.1')
        sp.run(['bash', 'benchmarks/c-api/p171_native.sh', 'target/libheif-bench/libheif-1.23.7',
                sdk / 'include', target / 'libheif.so.1', tmp], check=True)
        print('Rebuild verified. Binary equality:', sha(rebuilt) == sha(lib))


if __name__ == '__main__':
    main()
