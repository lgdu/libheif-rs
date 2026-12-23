# SPDX-License-Identifier: LGPL-3.0-or-later
"""Replay a matched encode. The result is diagnostic and never scored."""
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import argparse
import os
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from run import Bench, CROPS, synthetic, write


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ['work','sdk','output','phone','three']:
        parser.add_argument('--'+name, type=Path, required=True)
    args = parser.parse_args()
    rows = []
    os.umask(0o077)
    with TemporaryDirectory(dir=args.work) as t:
        folder = Path(t)
        bench = Bench(SimpleNamespace(work=args.work, output=folder/'scratch', sdk=args.sdk, rounds=0))
        for case, image in [('S',None), ('P',args.phone), ('T',args.three)]:
            raw = folder/'input.bin'
            raw.write_bytes(synthetic() if image is None else bench.crop(case, image))
            layout = CROPS[case][2:] if image else (512,384,3)
            for cpus in bench.cpus:
                os.sched_setaffinity(0, cpus)
                bench.threads = len(cpus)
                file = folder/'expected.heic'
                file.write_bytes(bench.call('D','encode',raw,*layout,90,'file')[0])
                for i in range(4):
                    with raw.open('rb') as src:
                        data = subprocess.check_output([args.work/'profile/release/profile',
                            str(bench.threads), *map(str,layout), file], stdin=src, env=bench.env['D'])
                    total, base, gain, mux, calls = map(int,data.split())
                    if i:
                        rows.append(dict(case=case,threads=len(cpus),trial=i,total_ns=total,
                                         base_x265_ns=base,gain_x265_ns=gain,mux_ns=mux,
                                         x265_calls=calls,fraction=(base+gain)/total,exact=True))
                print(case,len(cpus),flush=True)
                write(args.output,rows)


if __name__=='__main__':
    main()
