#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Audit the P11 switch inventory after the seven native Linux builds.

Each build-*.sh work directory can be selected with its usual *_WORK
variable. CMake columns describe the actual requested and linked backends
in these builds. Rust defaults apply to the indicated Cargo package, not
to the workspace default-members or to a machine's runtime capabilities.
"""

import argparse
from collections import Counter
import csv
import json
import os
from pathlib import Path
import re
import subprocess

from interop import ROOT, require
from profiles import save

BUILDS = {
    'backends': ('BACKEND_WORK', 'decoder-backends'),
    'jpeg': ('JPEG_WORK', 'jpeg-interop'),
    'j2k': ('J2K_WORK', 'j2k'),
    'avc': ('AVC_WORK', 'avc'),
    'vvc': ('VVC_WORK', 'vvc'),
    'alt': ('ALT_WORK', 'alt-encoders'),
    'uncompressed': ('UNCOMPRESSED_WORK', 'uncompressed'),
}

# Upstream plugin objects, matching Rust packages and their Cargo switch.
# JPEG and JPEG 2000 have package-wide support. In the sequence crate they
# are optional dependencies with a single switch for both directions.
BINDINGS = {
    'KVAZAAR': ('encoder_kvazaar', 'heic', 'kvazaar'),
    'UVG266': ('encoder_uvg266', 'vvc', 'uvg266'),
    'VVDEC': ('decoder_vvdec', 'vvc', 'vvdec'),
    'VVENC': ('encoder_vvenc', 'vvc', 'vvenc'),
    'X264': ('encoder_x264', 'avc', 'x264'),
    'OpenH264_DECODER': ('decoder_openh264', 'avc', 'openh264'),
    'AOM_DECODER': ('decoder_aom', 'avif', 'libaom-decoder'),
    'SvtEnc': ('encoder_svt', 'avif', 'svt'),
    'RAV1E': ('encoder_rav1e', 'avif', 'rav1e'),
    'JPEG_DECODER': ('decoder_jpeg', 'sequence', 'jpeg'),
    'JPEG_ENCODER': ('encoder_jpeg', 'sequence', 'jpeg'),
    'OpenJPEG_ENCODER': ('encoder_openjpeg', 'sequence', 'j2k'),
    'OpenJPEG_DECODER': ('decoder_openjpeg', 'sequence', 'j2k'),
    'FFMPEG_DECODER': ('decoder_ffmpeg', 'avif heic jpeg j2k avc vvc', 'ffmpeg'),
    'OPENJPH_ENCODER': ('encoder_openjph', 'j2k', 'openjph'),
    'UNCOMPRESSED_CODEC': ('decoder_uncompressed encoder_uncompressed', 'core', ''),
    'WEBCODECS': ('decoder_webcodecs', 'webcodecs', ''),
}


def inventory():
    source = ROOT / 'target/libheif-bench/libheif-1.23.7'
    lines = (source / 'CMakeLists.txt').read_text().splitlines()
    with (ROOT / 'docs/compatibility/config.csv').open(newline='') as f:
        switches = [r for r in csv.DictReader(f) if r['计划'] == 'P11' and r['条目'].startswith('WITH_')]
    expected = {'WITH_' + key for key in BINDINGS}
    require(len(switches) == len(expected) and {r['条目'] for r in switches} == expected, 'switch inventory')
    for row in switches:
        name = row['条目']
        location = row['上游位置']
        line = lines[int(location.removeprefix('CMakeLists.txt#L')) - 1].strip()
        m = re.fullmatch(r'(plugin_option|option)\((\w+) "([^"]+)" (ON|OFF)(?: (ON|OFF))?\)', line)
        require(m, location)
        kind, option, title, default, plugin = m.groups()
        require(('WITH_' + option if kind == 'plugin_option' else option) == name, location)
        require(row['上游声明或范围'] == f'默认 {default} {title}', name + ' default changed')
        yield name, default, plugin or ''


def build_profile(profile):
    variable, folder = BUILDS[profile]
    work = os.environ.get(variable) or ROOT / 'target' / folder
    oracle = Path(work).resolve() / 'oracle'
    cache = oracle / 'CMakeCache.txt'
    require(cache.is_file(), f'run build-{profile}.sh or set {variable}')
    values = dict(re.findall(r'^(\w+):\w+=(.*)$', cache.read_text(), re.MULTILINE))
    require(values['CMAKE_PROJECT_VERSION'] == '1.23.7', profile + ' version')
    require(values['ENABLE_PLUGIN_LOADING'] == 'OFF', profile + ' must use built-in plugins')
    target = oracle / 'libheif/CMakeFiles/heif.dir'
    link = target / 'link.txt'
    if link.exists():
        command = link.read_text()
    else:
        # Ninja lists the target's objects on the build line for libheif.
        command = '\n'.join(line for line in (oracle / 'build.ninja').read_text().splitlines()
                            if line.startswith('build libheif/libheif.so'))
    require(command and (oracle / 'libheif/libheif.so').is_file(), profile + ' library missing')
    linked = set(re.findall(r'/plugins/(\w+)\.cc\.o\b', command))
    require(linked, profile + ' link inputs missing')
    for key, (objects, _, _) in BINDINGS.items():
        name = 'WITH_' + key
        require(values[name] in ('ON', 'OFF'), profile + ' ' + name)
        for obj in objects.split():
            # Stale object files can survive CMake reconfiguration. Check
            # both current link membership and actual build output.
            require((obj in linked) == (values[name] == 'ON'), f'{profile} {name} link mismatch')
            if obj in linked:
                require((target / 'plugins' / (obj + '.cc.o')).is_file(), f'{profile} missing {obj}')
    return values


def enabled(features, name):
    active = set()
    todo = list(features.get(name, []))
    while todo:
        item = todo.pop()
        if item not in active:
            active.add(item)
            todo.extend(features.get(item, []))
    return active


def cargo():
    command = ['cargo', 'metadata', '--offline', '--locked', '--no-deps', '--format-version', '1']
    data = json.loads(subprocess.check_output(command, cwd=ROOT))
    return {p['name']: p['features'] for p in data['packages']}


def rust_binding(packages, crates, feature, default):
    names = ['heif-' + c for c in crates.split()]
    for name in names:
        require(name in packages, name)
    if not feature:
        if names == ['heif-core']:
            require('compression' in packages['heif-core'], 'missing compression feature')
            return ['ON', '', 'no', 'built-in', 'Core planes are built in. Compression is optional.']
        return ['n/a', '', 'no', 'standalone', 'Separate WebAssembly package. Browser support varies.']
    defaults = set()
    requires = set()
    for name in names:
        features = packages[name]
        require(feature in features, name + '/' + feature)
        defaults.add('ON' if feature in enabled(features, 'default') else 'OFF')
        requires.update(enabled(features, feature))
    require(len(defaults) == 1, 'different package defaults for ' + feature)
    rust_default = defaults.pop()
    if names == ['heif-sequence']:
        package = 'heif-' + feature
        require(package in packages and 'dep:' + package in requires, 'missing optional ' + package)
        semantics = ['no', 'coupled', f'{package} always links both directions. Optional in sequences.']
    elif len(names) > 1:
        forwarding = enabled(packages['heif-sequence'], feature)
        for name in names:
            require({name + '/' + feature, name + '?/' + feature} & forwarding, name + ' forwarding')
        semantics = ['per-crate', 'per-crate', 'Software decoding. Sequence feature forwards to enabled codecs.']
    else:
        comparison = 'matching-default' if default == rust_default else 'different-default'
        semantics = ['yes', comparison, 'Cargo feature with a build-time adapter.']
    return [rust_default, ' '.join(sorted(requires)), *semantics]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, default=ROOT / 'target/backend-switches')
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    require(args.work.resolve() != (ROOT / 'docs').resolve(), 'choose a separate output directory')
    args.work.mkdir(parents=True, exist_ok=True)
    profiles = [build_profile(profile) for profile in BUILDS]
    packages = cargo()
    rows = []
    for name, default, plugin in inventory():
        objects, crates, feature = BINDINGS[name.removeprefix('WITH_')]
        flags = [profile[name] for profile in profiles]
        binding = rust_binding(packages, crates, feature, default)
        rows.append([name, default, plugin, *flags, objects,
                     ' '.join('heif-' + c for c in crates.split()), feature, *binding])
    header = ('switch upstream_default plugin_default ' + ' '.join(BUILDS)
              + ' objects rust_crate rust_feature rust_default rust_requires independent comparison scope')
    save(args.work, 'backend-switches', header, rows, args.check)
    print(len(rows), 'switches,', len(profiles), 'builds,', Counter(row[-2] for row in rows))


if __name__ == '__main__':
    main()
