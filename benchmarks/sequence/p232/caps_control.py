#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Isolate a stale hvcC at the first two switches of P23's flat stsd export.

No seeking, edits to the file, synthetic parameter sets or external clock.
Only the decoder configuration of the first pair changes. When the second
pair is present it always has its own, correct configuration. Every cell is
a new process, with a fixed deadline, and its full output is retained.
"""
from argparse import ArgumentParser
from collections import Counter
import csv
from hashlib import sha256
import json
import os
from pathlib import Path
import platform
import subprocess
import sys

from cold_seek import DEADLINE, check
from paired_seek import digest, providers_for
from switch_config import mapping, primary_units, identifier
from tail_seek import pairs, state


def feed(path, start, length, stale):
    from seek import Gst, inspect

    frames = mapping(path)
    Gst.init(None)
    pipeline = Gst.parse_launch(
        "appsrc name=src format=time ! h265parse ! libde265dec ! "
        "appsink name=dst sync=false wait-on-eos=false enable-last-sample=false"
    )
    src, sink = (pipeline.get_by_name(n) for n in ("src", "dst"))
    bus = pipeline.get_bus()
    result = []
    try:
        pipeline.set_state(Gst.State.PLAYING)
        for i in range(start, start + length):
            if i % 2 == 0:
                index = i - 2 if stale and i == start else i
                _, (codec, w, h, config), _ = frames[index]
                caps = Gst.Caps.from_string(
                    f"video/x-h265,stream-format={codec},alignment=au,width={w},height={h},framerate=25/1"
                )
                caps.set_value("codec_data", Gst.Buffer.new_wrapped(config))
                src.set_property("caps", caps)
            buf = Gst.Buffer.new_wrapped(frames[i][2])
            buf.pts = buf.dts = i * 40 * Gst.MSECOND
            buf.duration = 40 * Gst.MSECOND
            if i % 2:
                buf.set_flags(Gst.BufferFlags.DELTA_UNIT)
            check(src.emit("push-buffer", buf) == Gst.FlowReturn.OK, i)
        src.emit("end-of-stream")
        while sample := sink.try_pull_sample(2 * Gst.SECOND):
            result.append(inspect(sample) + [sample.get_buffer().pts])
        msg = bus.timed_pop_filtered(Gst.SECOND, Gst.MessageType.EOS | Gst.MessageType.ERROR)
        status, error = "no-end", ""
        if msg is not None:
            status = "eos" if msg.type == Gst.MessageType.EOS else "error"
            if status == "error":
                reason, _ = msg.parse_error()
                error = f"{reason.domain}/{reason.code}"
        print(json.dumps([status, error, result]), flush=True)
    finally:
        pipeline.set_state(Gst.State.NULL)


def process(root, env, path, frames, start, length, stale):
    target = start * 40
    args = ["/usr/bin/python3", __file__, "feed", path, str(start), str(length), str(stale)]
    try:
        p = subprocess.run(args, env=env, capture_output=True, timeout=DEADLINE)
        check(p.returncode == 0, path, args[4:], p.returncode, p.stderr[-300:])
        line, closed = p.stdout, 1
    except subprocess.TimeoutExpired as e:
        line, closed = e.stdout, 0
    status, error, samples = json.loads(line) if line else ("timeout", "", [])
    selected = frames[start - 2 if stale else start]
    checks = [state(root, target + 40 * i, sample) for i, sample in enumerate(samples)]
    if not stale:
        check(status == "eos" and closed and checks == ["match"] * length, path, target, length, checks)
    return dict(target_ms=target, packets=length, source="previous" if stale else "current",
                packet_sha256=" ".join(sha256(f[2]).hexdigest() for f in frames[start:start+length]),
                expected_config=identifier(frames[start][1][-1]), config=identifier(selected[1][-1]),
                next_config=identifier(frames[start+2][1][-1]) if length == 4 else "",
                first=checks[0] if checks else "no-output", status=status, error=error, closed=closed,
                samples=json.dumps(samples, separators=(",", ":")))


def main():
    parser = ArgumentParser(description=__doc__)
    for name in ("run", "source", "upstream", "rust", "output"):
        parser.add_argument("--" + name, type=Path, required=True)
    args = parser.parse_args()
    version, providers, env, hashes, controls = providers_for(args, pairs)
    path = args.run / "switches-stsd-flat.mp4"
    base, frames = mapping(args.source), mapping(path)
    check([list(primary_units(f)) for f in frames] == [list(primary_units(f)) for f in base] * 3, path)
    check({f[1][:3] for f in frames} == {("hvc1", 128, 256)}, "configuration must be the only variable")
    check(len({f[1][3] for f in frames}) == 2 and frames[0][1][3] != frames[2][1][3], "need two hvcC descriptions")
    check(all(f[1] == frames[i % 4 // 2 * 2][1] for i, f in enumerate(frames)), "irregular configuration")
    rows = []
    for trial in (1, 2):
        order = list(providers) if trial == 1 else list(reversed(providers))
        for start, length in ((2, 2), (2, 4), (4, 2), (4, 4)):
            for pos, provider in enumerate(order, 1):
                child = dict(os.environ, LD_LIBRARY_PATH=env[provider])
                for stale in ((0, 1) if trial == 1 else (1, 0)):
                    result = process(args.run, child, path, frames, start, length, stale)
                    rows.append(dict(arch=platform.machine(), plugin=version, provider=provider,
                                     file=path.name, input_sha256=digest(path), trial=trial, position=pos,
                                     decoder_sha256=hashes[provider], direct_sha256=controls[provider],
                                     **result))
        print(trial, Counter((r["source"], r["first"]) for r in rows), flush=True)
    args.output.parent.mkdir(exist_ok=True, parents=True)
    with args.output.open("w", newline="") as f:
        writer = csv.DictWriter(f, fieldnames=list(rows[0]), lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)


if __name__ == "__main__":
    if sys.argv[1:2] == ["feed"]:
        feed(Path(sys.argv[2]), *map(int, sys.argv[3:]))
    else:
        main()
