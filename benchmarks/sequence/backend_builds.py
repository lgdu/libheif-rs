#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Exercise the 17 backend switches on Linux after backend_switches.py.

Use the seven build-*.sh environments together (including CMAKE_PREFIX_PATH,
PKG_CONFIG_PATH and LD_LIBRARY_PATH), and install Rust's wasm32-unknown-unknown
target. CMake columns describe fresh *configure-only* plans for the 17 switches,
with plugin loading and unrelated codecs disabled. Installed profiles are
separate runtime checks against the seven existing libheif builds.

Each Cargo check targets one library. Explicit enables just the named feature
and its prerequisites without defaults. Missing hides development metadata
from pkg-config and checks which package the build rejects. This is distinct
from a successful build with a decoder unavailable at runtime. Link every
native adapter into a temporary shared library with all symbols resolved.
For the explicit adapters also omit the corresponding -l argument and
require a link error naming the entry point used by that direction.
Runtime "loaded" means the referenced native entry point resolves, "available"
also requires the decoder's info/version query. This does not exercise media
I/O. WebCodecs checks the Wasm build only. The sequence feature column gives
the optional route tested via cargo tree. JPEG/OpenJPEG use both directions
unconditionally when building the standalone codec package.
"""

import argparse
from collections import Counter
import ctypes as ct
import json
import os
from pathlib import Path
import re
import subprocess
import sys
from tempfile import TemporaryDirectory

from backend_switches import BINDINGS, BUILDS, build_profile, cargo, enabled, inventory
from interop import ROOT, require
from profiles import save

# CMake find_package, pkg-config module, native symbol used by this direction.
DEPS = {
    'KVAZAAR': ('kvazaar', 'kvazaar', 'kvz_api_get'),
    'UVG266': ('UVG266', 'uvg266', 'uvg_api_get'),
    'VVDEC': ('vvdec', 'libvvdec', 'vvdec_get_version'),
    'VVENC': ('vvenc', 'libvvenc', 'vvenc_encoder_create'),
    'X264': ('X264', 'x264', 'x264_param_default_preset'),
    'OpenH264_DECODER': ('OpenH264', 'openh264', 'WelsCreateDecoder'),
    'AOM_DECODER': ('AOM', 'aom', 'aom_codec_av1_dx'),
    'SvtEnc': ('SvtEnc', 'SvtAv1Enc', 'svt_av1_get_version'),
    'RAV1E': ('RAV1E', 'rav1e', 'rav1e_version_short'),
    'JPEG_DECODER': ('JPEG', 'libjpeg', 'jpeg_start_decompress'),
    'JPEG_ENCODER': ('JPEG', 'libjpeg', 'jpeg_start_compress'),
    'OpenJPEG_ENCODER': ('OpenJPEG', 'libopenjp2', 'opj_create_compress'),
    'OpenJPEG_DECODER': ('OpenJPEG', 'libopenjp2', 'opj_create_decompress'),
    'FFMPEG_DECODER': ('FFMPEG', 'libavcodec', 'avcodec_find_decoder'),
    'OPENJPH_ENCODER': ('OPENJPH', 'openjph', 'ojph::codestream::'),
}
# heif_compression_format in heif_context.h. Format 0 omits some decoders.
FORMATS = {'heic': 1, 'avc': 2, 'jpeg': 3, 'avif': 4, 'vvc': 5, 'j2k': 7, 'core': 8, 'webcodecs': 1}
SCENARIOS = ('minimal', 'default', 'explicit', 'missing')
DECODERS = {'FFMPEG_DECODER', 'AOM_DECODER', 'VVDEC', 'OpenH264_DECODER', 'OpenJPEG_DECODER'}


def describe(path):
    """Run once per library in a fresh process to isolate plugin registries."""
    class Error(ct.Structure):
        _fields_ = [('code', ct.c_int), ('subcode', ct.c_int), ('message', ct.c_char_p)]

    lib = ct.CDLL(path)
    lib.heif_init.restype = Error
    require(lib.heif_init(None).code == 0, 'heif_init')
    result = {}
    for kind in ['encoder', 'decoder']:
        items = (ct.c_void_p * 64)()
        query = getattr(lib, f'heif_get_{kind}_descriptors')
        name = getattr(lib, f'heif_{kind}_descriptor_get_id_name')
        name.restype = ct.c_char_p
        name.argtypes = [ct.c_void_p]
        for codec, fmt in FORMATS.items():
            # OpenJPH advertises HTJ2K separately from OpenJPEG.
            formats = [fmt, 10] if codec == 'j2k' else [fmt]
            plugins = set()
            for code in formats:
                count = query(code, *([None] if kind == 'encoder' else []), items, len(items))
                require(0 <= count < len(items), 'descriptor count')
                plugins.update(kind + '_' + name(items[i]).decode() for i in range(count))
            result[kind + '/' + codec] = sorted(plugins)
    lib.heif_deinit()
    print(json.dumps(result))


def reference():
    installed = {}
    for profile, (variable, folder) in BUILDS.items():
        work = Path(os.environ.get(variable) or ROOT / 'target' / folder)
        library = work.resolve() / 'oracle/libheif/libheif.so'
        installed[profile] = json.loads(subprocess.check_output(
            [sys.executable, __file__, '--describe', library]))
    return installed


def configure(work, profiles, switches):
    source = ROOT / 'target/libheif-bench/libheif-1.23.7'
    base = ['cmake', '-S', source, '-G', 'Unix Makefiles', '-DBUILD_DOCUMENTATION=OFF',
            '-DBUILD_TESTING=OFF', '-DWITH_EXAMPLES=OFF', '-DWITH_GDK_PIXBUF=OFF',
            '-DENABLE_PLUGIN_LOADING=OFF', '-DWITH_LIBSHARPYUV=OFF', '-DWITH_HEADER_COMPRESSION=OFF',
            '-DWITH_LIBDE265=OFF', '-DWITH_X265=OFF', '-DWITH_DAV1D=OFF', '-DWITH_AOM_ENCODER=OFF']
    plans = {}
    for scenario in SCENARIOS:
        # Only seed dependency locations used by the existing oracle scripts.
        flags = []
        if scenario == 'explicit':
            for profile, prefixes in [('jpeg', ['JPEG']), ('backends', ['FFMPEG_avcodec', 'FFMPEG_avutil'])]:
                for prefix in prefixes:
                    for suffix in ['_INCLUDE_DIR', '_LIBRARY']:
                        key = prefix + suffix
                        flags.append(f'-D{key}={profiles[profile][key]}')
        if scenario != 'default':
            flags += [f'-D{name}={"OFF" if scenario == "minimal" else "ON"}' for name in switches]
        if scenario == 'missing':
            flags += ['-DCMAKE_DISABLE_FIND_PACKAGE_' + dep + '=TRUE' for dep in sorted({d[0] for d in DEPS.values()})]
        with TemporaryDirectory(dir=work) as directory:
            run = subprocess.run([*base, '-B', directory, *flags], text=True,
                                 stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
            require(run.returncode == 0, run.stdout)
            link = Path(directory, 'libheif/CMakeFiles/heif.dir/link.txt').read_text()
            objects = set(re.findall(r'/plugins/(\w+)\.cc\.o\b', link))
            for name, default in switches.items():
                key = name.removeprefix('WITH_')
                flag = default if scenario == 'default' else ('OFF' if scenario == 'minimal' else 'ON')
                expect = flag == 'ON' and not (scenario == 'missing' and key in DEPS)
                for obj in BINDINGS[key][0].split():
                    require((obj in objects) == expect, f'{scenario} {obj}: check CMake dependency paths')
                plans[scenario, key] = (flag, 'planned' if expect else 'omitted')
    return plans


def sequence(features):
    cmd = ['cargo', 'tree', '--offline', '--locked', '--package', 'heif-sequence', '--edges', 'normal',
           '--prefix', 'none', '--format', '{p}|{f}', '--no-default-features', '--features', features]
    lines = subprocess.check_output(cmd, cwd=ROOT, text=True).splitlines()
    return {line.split()[0].removeprefix('heif-'): line.split('|')[1].removesuffix(' (*)').split(',')
            for line in lines}


def sequence_checks():
    base = sequence('')
    ff = sequence('ffmpeg')
    full = sequence('ffmpeg,jpeg,j2k,avc,vvc')
    for codec in BINDINGS['FFMPEG_DECODER'][1].split():
        require(('ffmpeg' in ff.get(codec, [])) == (codec in {'heic', 'avif'}), codec + ' optional')
        require('ffmpeg' in full[codec], codec + ' ffmpeg forwarding')
    for codec in ['jpeg', 'j2k']:
        require(codec not in base and codec not in ff and codec in sequence(codec), codec + ' opt-in')


def missing_env(codec, missing, directory):
    # Only the prerequisite modules that are queried before the withheld
    # one are visible. No modifications to the installed development files.
    for module in {'avif': ['dav1d'], 'j2k': ['libopenjp2']}.get(codec, []):
        if module != missing:
            pcdir = subprocess.check_output(['pkg-config', '--variable=pcfiledir', module], text=True).strip()
            Path(directory, module + '.pc').symlink_to(Path(pcdir).resolve() / (module + '.pc'))
    env = dict(os.environ, PKG_CONFIG_PATH='', PKG_CONFIG_LIBDIR=directory)
    require(subprocess.run(['pkg-config', '--exists', missing], env=env).returncode != 0, missing)
    return env


def link_adapter(directory, build, codec, feature):
    paths = ['-L' + path.removeprefix('native=') for path in build['linked_paths']]
    static = [lib[7:] for lib in build['linked_libs'] if lib.startswith('static=')]
    libs = [lib.removeprefix('dylib=') for lib in build['linked_libs'] if not lib.startswith('static=')]
    so = Path(directory, 'adapter.so')
    cmd = [os.environ.get('CXX', 'c++'), '-shared', '-Wl,-z,defs,--no-as-needed', *paths,
           '-Wl,--whole-archive', *['-l' + name for name in static], '-Wl,--no-whole-archive',
           *['-l' + name for name in libs]]
    subprocess.run([*cmd, '-o', so], check=True)
    refs = subprocess.check_output(['nm', '-DCu', so], text=True)
    # An explicit JPEG/OpenJPEG build uses no features in the direct crate.
    # Keep prerequisite libraries in place and omit only the target library.
    for key, (_, module, symbol) in DEPS.items():
        _, crates, switch = BINDINGS[key]
        if switch != feature and not (crates == 'sequence' and not feature):
            continue
        if symbol in refs:
            omitted = '-l' + module.removeprefix('lib')
            probe = [arg for arg in cmd if arg != omitted]
            fail = subprocess.run([*probe, '-o', Path(directory, 'missing.so')], capture_output=True, text=True)
            require(fail.returncode != 0 and symbol in fail.stderr, f'{codec}: expected link error without {omitted}')
    lib = ct.CDLL(str(so))
    available = set()
    for key in DECODERS:
        if codec not in BINDINGS[key][1].split() and not (codec == 'j2k' and key == 'OpenJPEG_DECODER'):
            continue
        if DEPS[key][2] not in refs:
            continue
        if codec in ('avif', 'heic', 'jpeg'):
            alt = {'avif': 'av1', 'heic': 'hevc', 'jpeg': 'jpeg'}[codec]
            fn = getattr(lib, f'heif_rs_{alt}_alt_info')
            args = (int(key == 'AOM_DECODER'), 0)
        else:
            fn = getattr(lib, f'heif_rs_{codec}_version')
            args = (int(key == 'FFMPEG_DECODER'),)
        fn.restype = ct.c_char_p
        if fn(*args):
            available.add(key)
    return ' '.join(sorted(libs)), refs, available


def check(work, codec, feature, missing):
    package = 'heif-' + codec
    cmd = ['cargo', 'check', '--lib', '--offline', '--locked', '--package', package, '--message-format=json']
    if feature != 'default':
        cmd.append('--no-default-features')
        if feature:
            cmd.extend(['--features', feature])
    if codec == 'webcodecs':
        cmd.extend(['--target', 'wasm32-unknown-unknown'])
    with TemporaryDirectory(dir=work) as directory:
        env = missing_env(codec, missing, directory) if missing else os.environ.copy()
        env.update(CARGO_TARGET_DIR=str(work / 'target'), CARGO_PROFILE_DEV_DEBUG='0', CARGO_INCREMENTAL='0')
        run = subprocess.run(cmd, cwd=ROOT, env=env, text=True, capture_output=True)
        if missing:
            message = re.escape('install ' + missing) + r'(?: >= [0-9.]+)? development files'
            require(run.returncode != 0 and re.search(message, run.stderr),
                    f'{package} {feature} {missing}: {run.stderr}')
            return '', '', '', set()
        require(run.returncode == 0, run.stderr + run.stdout[-2000:])
        messages = [json.loads(line) for line in run.stdout.splitlines()]
        artifact, = [m for m in messages if m['reason'] == 'compiler-artifact'
                     and m['target']['name'] == package.replace('-', '_')]
        features = ' '.join(sorted(artifact['features']))
        if codec in ('core', 'webcodecs'):
            return features, '', '', set()
        build, = [m for m in messages if m['reason'] == 'build-script-executed'
                  and m['package_id'] == artifact['package_id']]
        return features, *link_adapter(directory, build, codec, feature)


def rows(work, packages, switches, profiles, installed, plans):
    results = {}
    for name in switches:
        key = name.removeprefix('WITH_')
        objects, codecs, feature = BINDINGS[key]
        coupled = codecs == 'sequence'
        for codec in ([feature] if coupled else codecs.split()):
            package = 'heif-' + codec
            sequence_feature = feature if coupled else ''
            if feature == 'ffmpeg':
                sequence_feature = 'ffmpeg' if codec in ('avif', 'heic') else 'ffmpeg,' + codec
            actual = []
            for profile in BUILDS:
                for obj in objects.split():
                    kind = obj.split('_')[0]
                    present = obj in installed[profile][kind + '/' + codec]
                    require(present == (profiles[profile][name] == 'ON'), f'{profile} {obj} {codec}')
                if profiles[profile][name] == 'ON':
                    actual.append(profile)
            for scenario in SCENARIOS:
                dep = DEPS.get(key)
                missing = dep[1] if dep and scenario == 'missing' else ''
                selected = '' if coupled or scenario == 'minimal' else feature
                if scenario == 'default':
                    selected = 'default'
                prefix = [name, package, scenario, *plans[scenario, key], ' '.join(actual),
                          sequence_feature, selected or 'none']
                if scenario == 'missing' and not dep:
                    yield [*prefix, '', 'n/a', '', '', '', 'no-external-codec']
                    continue
                args = codec, selected, missing
                if args not in results:
                    results[args] = check(work, *args)
                features, libs, refs, available = results[args]
                if missing:
                    yield [*prefix, missing, 'rejected', '', '', '', 'not-built']
                    continue
                if dep:
                    linked = dep[2] in refs
                    expected = coupled or feature == selected or (
                        selected == 'default' and feature in enabled(packages[package], 'default'))
                    require(linked == expected, f'{key} {package} {scenario} adapter reference to {dep[2]}')
                    status = 'loaded' if linked else 'off'
                    if linked and key in DECODERS:
                        status = 'available' if key in available else 'unavailable'
                    symbol = dep[2] if linked else ''
                else:
                    status = 'wasm-checked' if codec == 'webcodecs' else 'built-in'
                    symbol = ''
                yield [*prefix, '', 'checked', features, libs, symbol, status]
    print(len(results), 'distinct cargo checks')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, default=ROOT / 'target/backend-builds')
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    work = args.work.resolve()
    require(work != (ROOT / 'docs').resolve(), 'choose a separate output directory')
    work.mkdir(parents=True, exist_ok=True)
    switches = {name: default for name, default, _ in inventory()}
    profiles = {profile: build_profile(profile) for profile in BUILDS}
    installed = reference()
    sequence_checks()
    plans = configure(work, profiles, switches)
    table = list(rows(work, cargo(), switches, profiles, installed, plans))
    header = ('switch package scenario upstream_option upstream_link_plan installed_profiles '
              'sequence_feature cargo_request withheld cargo_result active_features native_libraries '
              'adapter_reference_prefix runtime')
    save(work, 'backend-builds', header, table, args.check)
    print(len(table), 'cases', Counter(row[-1] for row in table))


if __name__ == '__main__':
    if len(sys.argv) == 3 and sys.argv[1] == '--describe':
        describe(sys.argv[2])
    else:
        main()
