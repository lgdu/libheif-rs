# SPDX-License-Identifier: LGPL-3.0-or-later
"""Verify both public animations after fragmentation using the original C client."""
import argparse
import csv
import hashlib
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "c-api"))
from extended import ANIMATIONS, ROOT, run, video  # noqa: E402


def compare(args, tmp):
    for codec, (relpath, n) in ANIMATIONS.items():
        source = ROOT / "target" / relpath
        client = args.work / "sequence"
        expected = run(client, args.original, "read", source, str(n))
        video(expected.decode().splitlines(), n)
        for policy in ("time", "sync"):
            out = tmp / "fragmented.mp4"
            result = subprocess.check_output([args.work / "fragment-probes/interop", f"public-{policy}",
                                              source, out], text=True, timeout=90)
            chunks, packets, cover = map(int, result.split())
            assert chunks == (5 if policy == "time" else 1) and packets == n and cover > 0
            actual = run(client, args.rust, "read", out, str(n))
            assert expected == actual, (codec, policy, "C transcript changed")
            yield [codec, policy, chunks, packets, cover, n, hashlib.sha256(actual).hexdigest()]


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("work", "original", "rust"):
        parser.add_argument("--" + name, type=Path, required=True)
    args = parser.parse_args()
    with TemporaryDirectory(dir=args.work) as directory:
        rows = list(compare(args, Path(directory)))
    with (args.work / "p141c-covers.csv").open("w", newline="") as f:
        writer = csv.writer(f, lineterminator="\n")
        writer.writerow("codec policy fragments packets cover_bytes matching_frames transcript_sha256".split())
        writer.writerows(rows)
