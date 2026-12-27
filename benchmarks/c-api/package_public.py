#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare installed tools. Keep raw output and sample metadata out of the reports."""
import argparse
from collections import Counter
import csv
from hashlib import sha256
import os
from pathlib import Path
import platform
import subprocess

from compare import GOLDEN, TARGET, cases, require

HEADER = ['arch', 'tool', 'set', 'attempted', 'exact', 'both_rejected', 'only_original', 'only_rust', 'extra_audio']
# Only these six paths differ in availability or information output.
INFO_REJECTED = {
    'broken-ftyp.heic', 'jpeg-with-heic-extension.heic',
    'android_jni/avifandroidjni/src/androidTest/assets/animated_avif/Chimera-AV1-10bit-480x270.avif',
}
AUDIO = (b"track 2\n  handler: 'soun' = unknown\n  repetitions: 1 (single playback)\n"
         b"  sample entry type: mp4a\n  sample auxiliary information: ---\n")
EXPECTED = [
    ['heif-info', 'HEIC', 106, 103, 2, 1, 0, 0],
    ['heif-info', 'AVIF', 251, 249, 1, 0, 0, 1],
    ['heif-test', 'HEIC', 103, 103, 0, 0, 0, 0],
    ['heif-test', 'AVIF', 248, 247, 0, 0, 1, 0],
]


def run(command, env):
    result = subprocess.run(command, env=env, capture_output=True, timeout=120)
    require(result.returncode >= 0, f'{command[0].name} terminated by signal {-result.returncode}')
    return result.returncode, result.stdout


def inspect(tool, path, name, environments):
    (old, before), (new, after) = (run([tool, path], env) for env in environments)
    if name in INFO_REJECTED:
        require(old != 0 and new != 0, 'unexpected header acceptance')
        return 'both_rejected'
    if path.name == 'broken-truncated.heic':
        require(old == 0 and new != 0, 'truncated header status')
        return 'only_original'
    require(old == new == 0 and before and after, 'header read')
    if path.name == 'colors-animated-8bpc-audio.avif':
        require(after.count(AUDIO) == 1 and before == after.replace(AUDIO, b''), 'unexpected audio track text')
        return 'extra_audio'
    if path.name == 'stereo_pair.heic':
        for text in (b'camera intrinsic matrix:', b'camera extrinsic matrix:'):
            require(before.count(text) == 2, 'missing stereo calibration')
    require(before == after, 'header output changed')
    return 'exact'


def pixels(tool, path, item, environments):
    def read(env):
        # Compare all visible plane bytes, without holding two frame buffers.
        status, data = run([tool, '--decode-img', item, path], env)
        require(status == 0, 'plane command failed')
        return len(data), sha256(data).digest()

    before, after = map(read, environments)
    if path.name == 'quebec_3layer_op2.avif':
        # This upstream tool can exit successfully with no output.
        require(before[0] == 0 and after[0] == 98280, 'operating point difference changed')
        return 'only_rust'
    require(before[0] and before == after, 'native planes differ')
    return 'exact'


def execute(args):
    with GOLDEN.open() as stream:
        records = list(csv.DictReader(stream))
    counts = Counter()
    common = dict(os.environ, LC_ALL='C', LD_BIND_NOW='1')
    common.pop('LIBHEIF_PLUGIN_PATH', None)
    environments = [dict(common, LD_LIBRARY_PATH=os.pathsep.join(filter(None, [str(lib), common.get('LD_LIBRARY_PATH')])))
                    for lib in (args.original, args.prefix / 'lib')]
    for i, ((kind, source, name, path, digest), record) in enumerate(zip(cases(args), records, strict=True), 1):
        require((kind, source, name) == tuple(record[k] for k in ('set', 'source', 'path'))
                and sha256(path.read_bytes()).hexdigest() == digest, f'manifest mismatch at {i}')
        try:
            outcome = inspect(args.prefix / 'bin/heif-info', path, name, environments)
            counts['heif-info', kind, outcome] += 1
            # No item ID is supplied by either C client for six rejected files.
            if item := record['rust_id'] or record['original_id']:
                outcome = pixels(args.prefix / 'bin/heif-test', path, item, environments)
                counts['heif-test', kind, outcome] += 1
        except ValueError as err:
            raise ValueError(f'public CLI case {i}: {err}') from err
    with (args.work / 'p13-cli-public.csv').open('w') as stream:
        out = csv.writer(stream, lineterminator='\n')
        out.writerow(HEADER)
        for expected in EXPECTED:
            command, kind = expected[:2]
            values = [counts[command, kind, k] for k in HEADER[4:]]
            row = [command, kind, sum(values), *values]
            require(row == expected, f'incomplete CLI results: {row}')
            out.writerow([platform.machine(), *row])
    print('Verified 357 header reports and 351 native plane commands')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--heic', type=Path, default=TARGET / 'heic-public/data')
    parser.add_argument('--avif', type=Path, default=TARGET / 'avif-iso/official')
    for name in ('prefix', 'work', 'original'):
        parser.add_argument('--' + name, type=Path, required=True)
    execute(parser.parse_args())
