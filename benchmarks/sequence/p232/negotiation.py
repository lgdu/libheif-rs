#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Attribute switch seeks using the selected packets, caps, samples and isolated AU pairs."""
from argparse import ArgumentParser
from collections import Counter
import csv
from hashlib import sha256
import json
import os
from pathlib import Path
import platform
import subprocess

from cold_seek import HERE, DEADLINE, check
from paired_seek import digest, providers_for
from switch_config import identifier, mapping, primary_units
from tail_seek import ORDER, pairs, state


def run(path, ms, env, control=False):
    command = ["/usr/bin/python3", HERE / "negotiate.py"]
    if control:
        command.append("pair")
    try:
        proc = subprocess.run([*command, path, str(ms)], env=env, capture_output=True, timeout=DEADLINE)
        check(proc.returncode == 0, path, ms, proc.returncode, proc.stderr[-360:])
        output, log, ended = proc.stdout, proc.stderr, True
    except subprocess.TimeoutExpired as exc:
        output, log, ended = exc.stdout or b"", exc.stderr or b"", False
    check(b"Traceback" not in log, path, log[-500:])
    lines = [json.loads(row) for row in output.splitlines() if row.startswith(b"[") and row.endswith(b"]")]
    trace = [json.loads(r[6:]) for r in log.splitlines() if r.startswith(b"trace:")]
    if control:
        return (lines[0][1] if lines else []), ended
    return lines, trace, ended


def stages(lines, ms):
    # A flush seek can overlap the previous streaming segment. For each
    # pad use its own SEGMENT boundary, then locate the requested buffer.
    for pad in ("demux", "parser-src", "decoder-sink", "decoder-src"):
        seen, segment, returned = False, False, []
        for r in lines:
            if r == ["seek"]:
                seen = True
            if not seen or r[0] != pad:
                continue
            if r[1] == "segment":
                segment, returned = True, []
            if segment and r[1] == "buffer":
                returned.append(r)
        item = next((r for r in returned if r[6] == ms), None)
        yield pad, item, returned


def observations(root, path, ms, env, table):
    idx, (codec, _, _, header), payload = table[ms // 40]
    want = identifier(header)
    payload_id = sha256(payload).hexdigest()[:16]
    lines, trace, ended = run(path, ms, env)
    attrs = dict(trace)
    if ended:
        check(trace[-1][0] == "done" and attrs["decoder"] == "libde265dec", path, trace)
    expected = digest(root / f"base-{ms // 40 % 4}.yuv")
    sample = attrs.get("sample")
    if not sample and ended:
        sample = next(v[1] for v in lines if v[0] == "result")
    result = state(root, ms, sample) if sample else "no-sample"
    ts = size = pixels = duration = presented = ""
    if isinstance(sample, list):
        pixels, presented, duration = sample[:3]
        ts = sample[5] // 1_000_000
        size = f"{sample[3]}x{sample[4]}"
    data = dict(description=idx, stream=codec, expected_config=want, expected_packet=payload_id,
                expected_yuv=expected, got_yuv=pixels, actual_ms=ts, presented_ns=presented,
                duration_ns=duration, size=size, observed=result,
                phase=trace[-1][0] if trace else "startup", closed=int(ended))
    for pad, item, buffers in stages(lines, ms):
        if pad == "demux":
            data.update(demux_packet=item[10] if item else "", demux_config=item[5] if item else "",
                        first_demux_ms=buffers[0][6] if buffers else "", demux_duration_ms=item[7] if item else "",
                        demux_matches=int(item[10] == payload_id and item[5] == want) if item else "")
        elif pad == "parser-src":
            data.update(parser_config=item[5] if item else "")
        elif pad == "decoder-sink":
            data.update(decoder_config=item[5] if item else "", nals=item[8] if item else "",
                        decoder_input_ms=" ".join(str(b[6]) for b in buffers[:6]))
        else:
            data.update(decoder_output_ms=" ".join(str(b[6]) for b in buffers[:4]),
                        decoder_size=f"{item[3]}x{item[4]}" if item else "",
                        decoder_duration_ms=item[7] if item else "")
    if data["demux_packet"]:
        check(data["demux_packet"] == payload_id, path, ms, data)
    return data


def cases(args):
    src = mapping(args.source)
    base = [list(primary_units(item)) for item in src]
    check(len(base) == 4 and all(base), "FATE input")
    yield args.source, src, (80, 120)
    for mode in ("stsd", "hvc1", "hev1"):
        for cut in ("flat", "time", "sync"):
            path = args.run / f"switches-{mode}-{cut}.mp4"
            table = mapping(path)
            check([list(primary_units(item)) for item in table] == base * 3, path, "coded pictures")
            yield path, table, ORDER if cut == "flat" else (160,)


def main():
    p = ArgumentParser(description=__doc__)
    for option in ("run", "source", "upstream", "rust", "output"):
        p.add_argument("--" + option, type=Path, required=True)
    args = p.parse_args()
    version, providers, env, hashes, controls = providers_for(args, pairs)
    rows = []
    for path, table, times in cases(args):
        for ms in times:
            for attempt in [1, 2]:
                order = list(providers) if attempt == 1 else list(reversed(providers))
                for position, provider in enumerate(order, 1):
                    child = dict(os.environ, LD_LIBRARY_PATH=env[provider], GST_DEBUG="1", GST_DEBUG_NO_COLOR="1")
                    child.pop("GST_DEBUG_FILE", None)
                    data = observations(args.run, path, ms, child, table)
                    replay, done = "", ""
                    if ms == 160:
                        frames, finished = run(path, ms, child, control=True)
                        done = int(finished)
                        replay = " ".join(state(args.run, ms+40*i, f) for i, f in enumerate(frames))
                        check(replay == "match match", path, provider, frames)
                    rows.append(dict(arch=platform.machine(), plugin=version, provider=provider,
                                     file=path.name, input_sha256=digest(path), trial=attempt, position=position,
                                     decoder_sha256=hashes[provider], direct_sha256=controls[provider],
                                     target_ms=ms, **data, replay=replay, replay_closed=done))
        print(path.name, len(rows), Counter(r["observed"] for r in rows), flush=True)
    check(len(rows) == 92, len(rows))
    args.output.parent.mkdir(exist_ok=True, parents=True)
    with args.output.open("w", newline="") as f:
        writer = csv.DictWriter(f, fieldnames=list(rows[0]), lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)


if __name__ == "__main__":
    main()
