#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check P25 selection, packet, configuration, rendering and shutdown independently."""
from argparse import ArgumentParser
from collections import Counter, defaultdict
import csv
import io
from itertools import product
from pathlib import Path
import re

from tail_report import EXPORTS, PROVIDERS, RESET, TIMES, check, classify, read, reference


HOSTS = ("x86_64", "aarch64", "local")
FORMATS = ("stsd", "hvc1", "hev1")
KEYS = ("match", "different-time", "different-size", "different-duration", "different-pixels",
        "no-output", "no-preroll", "no-sample")
# From the original FATE sample and the three exports. A flat export repeats
# those four access units. The no-config-change variant carries parameter sets.
CONFIGS = {"small": "3887eeb3ef89", "large": "6bc453515a17", "inline": "1cb1c25b419a"}
PACKETS = {(False, 0): "a23df32e39a8eee6", (True, 0): "c45e42e74300a9d6",
           (False, 2): "926bf82d791650a3", (True, 2): "221ff47064b23726",
           (False, 3): "dce3705e364d43db", (True, 3): "dce3705e364d43db"}


def cases():
    yield "switch.mov", (80, 120)
    for mode, cut in product(FORMATS, ("flat", "time", "sync")):
        yield f"switches-{mode}-{cut}.mp4", TIMES if cut == "flat" else (160,)


def rendered(row, ms, pixels):
    # Keep missing samples and timeouts distinct. A frame can be observed
    # at the sink before the pipeline fails to stop within the deadline.
    state = row["observed"]
    if not row["got_yuv"]:
        check(state in {"no-output", "no-preroll", "no-sample"} and
              not any(row[k] for k in ("actual_ms", "presented_ns", "duration_ns", "size")), row)
        return state
    w, h = map(int, row["size"].split("x"))
    stamp = int(row["actual_ms"]) * 1_000_000
    sample = [row["got_yuv"], int(row["presented_ns"]), int(row["duration_ns"]), w, h, stamp]
    check(classify(sample, EXPORTS[0], ms, pixels) == state, "stale sample verdict", row)
    return state


def verify(row, ms, pixels):
    inline = row["file"].startswith("switches-hev1-")
    small = ms == 160
    config = CONFIGS["inline" if inline else "small" if small else "large"]
    packet = PACKETS[inline, ms // 40 % 4]
    check(row["expected_yuv"] == pixels[EXPORTS[0], ms] and row["expected_config"] == config and
          row["expected_packet"] == packet and row["description"] == ("1" if inline or small else "2") and
          row["stream"] == ("hev1" if inline else "hvc1"), row)
    check(row["closed"] in {"0", "1"} and (row["phase"] == "done") == (row["closed"] == "1"), row)
    if small:
        check(row["replay"] == "match match" and row["replay_closed"] in {"0", "1"}, row)
    else:
        check(not row["replay"] and not row["replay_closed"], row)
    if row["demux_packet"]:
        check(row["demux_packet"] == packet and
              row["demux_matches"] == str(int(row["demux_config"] == config)), row)
    else:
        check(not row["demux_matches"], row)
    return rendered(row, ms, pixels)


def summarize_host(folder, host):
    pixels = reference(folder)
    tail = read(folder, "gst-tail-" + host)
    codecs = {(r["provider"], r["decoder_sha256"], r["plugin"]) for r in tail}
    check(len(codecs) == 2 and {c[0] for c in codecs} == set(PROVIDERS), host, codecs)
    identities = {(r["file"], r["input_sha256"]) for r in tail}
    check(len(identities) == 4, host, identities)
    wanted = {(name, ms, provider, t) for name, times in cases()
              for ms, provider, t in product(times, PROVIDERS, (1, 2))}
    counts = defaultdict(Counter)
    arch = "x86_64" if host == "local" else host
    for r in read(folder, "gst-negotiation-" + host):
        name, ms, provider, t = r["file"], int(r["target_ms"]), r["provider"], int(r["trial"])
        key = name, ms, provider, t
        check(key in wanted and r["arch"] == arch, host, key)
        wanted.remove(key)
        check((provider, r["decoder_sha256"], r["plugin"]) in codecs and r["direct_sha256"] == RESET,
              host, key, "decoder mismatch")
        check(r["position"] == ("1" if provider == PROVIDERS[t-1] else "2"), host, key, "trial order")
        if name == "switch.mov" or name in EXPORTS:
            check((name, r["input_sha256"]) in identities, host, name)
        state = verify(r, ms, pixels)
        c = counts[host, r["plugin"], provider, name, ms]
        c[state] += 1
        c["packet"] += bool(r["demux_packet"])
        c["stale_caps"] += r["demux_matches"] == "0"
        c["parameter_sets"] += r["nals"].startswith("32.33.34.")
        c["next_240"] += ms == 160 and r["actual_ms"] == "240"
        c["shutdown_timeout"] += r["phase"] == "stop" and r["closed"] == "0"
        c["deadline"] += r["closed"] == "0"
        c["pair"] += r["replay"] == "match match"
        c["pair_closed"] += r["replay_closed"] == "1"
    check(not wanted and len(counts) == 46, host, wanted)
    for key, cnt in sorted(counts.items()):
        check(sum(cnt[state] for state in KEYS) == 2, key, cnt)
        yield key, cnt


def summarize(folder):
    extra = ("packet", "stale_caps", "parameter_sets", "next_240", "deadline",
             "shutdown_timeout", "pair", "pair_closed")
    out = io.StringIO()
    writer = csv.writer(out, lineterminator="\n")
    writer.writerow(["host", "plugin", "provider", "file", "target_ms", "trials", *KEYS, *extra])
    for host in HOSTS:
        for key, cnt in summarize_host(folder, host):
            writer.writerow([*key, 2, *(cnt[field] for field in (*KEYS, *extra))])
    return out.getvalue().encode("utf-8")


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    dest = args.folder / "gst-negotiation-summary.csv"
    content = summarize(args.folder)
    if args.check:
        check(dest.read_bytes() == content, "stale negotiation summary")
    else:
        dest.write_bytes(content)
    print("276 seeks and 108 isolated controls, grouped by host, decoder, file and timestamp")
