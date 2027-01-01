#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Fixed, independent seeks at 80 ms. Distinguish errors before sampling from teardown."""
from argparse import ArgumentParser
from collections import Counter
import csv
import json
import os
from pathlib import Path
import platform
import subprocess

from cold_seek import DEADLINE, HERE, check
from paired_seek import digest, providers_for
from negotiation import stages
from switch_config import mapping, identifier
from tail_seek import pairs, state


def trial(folder, path, env, observed):
    args = [HERE / "negotiate.py"] if observed else [HERE / "seek.py", "--trace"]
    try:
        p = subprocess.run(["/usr/bin/python3", *args, path, "80"], capture_output=True,
                           timeout=DEADLINE, env=env)
        check(p.returncode == 0, p.returncode, p.stderr[-320:])
        data, log, closed = p.stdout, p.stderr, 1
    except subprocess.TimeoutExpired as e:
        data, log, closed = e.stdout or b"", e.stderr or b"", 0
    check(b"Traceback" not in log, "instrumentation failed")
    events = [json.loads(line[6:]) for line in log.splitlines() if line.startswith(b"trace:")]
    trace = dict(events)
    check(trace.get("decoder") == "libde265dec" and "seek" in trace, "decoder and preroll", events)
    sample = trace.get("sample")
    result = state(folder, 80, sample) if sample else "no-sample"
    check(not closed or events[-1][0] == "done", "incomplete trace")
    prefix, _, rest = log.partition(b'trace:["sample",')
    row = dict(observed=result, sample=json.dumps(sample, separators=(",", ":")),
               phase=events[-1][0], closed=closed)
    for key, text in (("before", prefix), ("after", rest)):
        row[key + "_short_buffer"] = int(b"invalid buffer size 24576 < 49152" in text)
        row[key + "_map_error"] = int(b"libde265-dec.c" in text and b"Failed to map" in text)
    lines = [json.loads(x) for x in data.splitlines() if x.startswith(b"[") and x.endswith(b"]")]
    if closed:
        check((lines[-1] == ["result", sample]) if observed else (lines == [[sample]]), "sample changed")
    for pad, item, buffers in stages(lines if observed else [], 80):
        row[pad + "_pts"] = " ".join(str(b[6]) for b in buffers)
        row[pad + "_config"] = item[5] if item else ""
        row[pad + "_packet"] = item[10] if item else ""
        if pad == "decoder-src":
            row["dimensions"] = f"{item[3]}x{item[4]}" if item else ""
    return row


def main():
    p = ArgumentParser(description=__doc__)
    for name in ("run", "source", "upstream", "rust", "output"):
        p.add_argument("--" + name, type=Path, required=True)
    args = p.parse_args()
    version, providers, env, hashes, controls = providers_for(args, pairs)
    path = args.run / "switches-stsd-flat.mp4"
    table = mapping(path)
    check(identifier(table[2][1][3]) == "6bc453515a17", "80 ms description")
    rows = []
    for i in range(1, 33):
        order = list(providers) if i % 2 else list(reversed(providers))
        for pos, dec in enumerate(order, 1):
            child = dict(os.environ, LD_LIBRARY_PATH=env[dec], GST_DEBUG="1", GST_DEBUG_NO_COLOR="1")
            child.pop("GST_DEBUG_FILE", None)
            for pads in ((0, 1) if (i - 1) % 4 < 2 else (1, 0)):
                result = trial(args.run, path, child, pads)
                rows.append(dict(arch=platform.machine(), plugin=version, provider=dec, file=path.name,
                                 input_sha256=digest(path), decoder_sha256=hashes[dec], direct_sha256=controls[dec],
                                 trial=i, position=pos, pad_probes=pads, target_ms=80, **result))
        if not i % 8:
            print(i, Counter((r["provider"], r["pad_probes"], r["observed"]) for r in rows), flush=True)
    args.output.parent.mkdir(exist_ok=True, parents=True)
    with args.output.open("w", newline="") as f:
        w = csv.DictWriter(f, fieldnames=list(rows[0]), lineterminator="\n")
        w.writeheader()
        w.writerows(rows)


if __name__ == "__main__":
    main()
