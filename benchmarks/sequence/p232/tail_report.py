#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Recompute each cold / ordered seek result independently from the P24 evidence."""

from argparse import ArgumentParser
from collections import Counter
import csv
import io
from itertools import product
import json
from pathlib import Path
import re


TIMES = (80, 120, 160, 280, 440)
EXPORTS = tuple(f"switches-{tag}-flat.mp4" for tag in ("stsd", "hvc1", "hev1"))
CASES = [("switch.mov", "single"), *product(EXPORTS, ("single", "ordered"))]
PROVIDERS = ("libde265", "libde265-rs")
OUTCOMES = ("match", "different-time", "different-size", "different-duration",
            "different-pixels", "no-output", "no-preroll", "timeout")
RESET = "55473e5b4a6f6178e448e8212f443135e9dc61cda35b52e8352defac4496a243"


def check(condition, *detail):
    if not condition:
        raise ValueError(detail)


def read(folder, name):
    with (folder / (name + ".csv")).open(encoding="utf-8", newline="") as f:
        return list(csv.DictReader(f))


def reference(folder):
    result = {}
    for row in read(folder, "../p23/p232-entry"):
        if row["file"] not in EXPORTS:
            continue
        t = int(row["target_ms"])
        key = row["file"], t
        check(key not in result and row["ffmpeg"] == "match", key)
        check(row["ffmpeg_sha256"] == row["reference_sha256"] and
              row["expected_ms"] == row["ffmpeg_ms"] == str(t) and
              row["expected_duration_ms"] == row["ffmpeg_duration_ms"] == "40", key)
        result[key] = row["reference_sha256"]
    check(result.keys() == set(product(EXPORTS, TIMES)), "reference timeline")
    for t in TIMES:
        check(len({result[name, t] for name in EXPORTS}) == 1, t)
    # The original FATE movie is exactly the first four frames of all three exports.
    result["switch.mov", 120] = result[EXPORTS[0], 120]
    return result


def classify(sample, name, t, reference_pixels):
    if isinstance(sample, str):
        check(sample in ("no-preroll", "no-output"), name, t, sample)
        return sample
    check(isinstance(sample, list) and len(sample) == 6, name, t, sample)
    pixels, pts, duration, width, height, raw_pts = sample
    check(re.fullmatch("[0-9a-f]{64}", pixels) and all(type(v) is int for v in sample[1:]),
          name, t, sample)
    if pts != t * 1_000_000 or raw_pts != pts:
        return "different-time"
    if (width, height) != (128, 128 if t == 160 else 256):
        return "different-size"
    if duration != 40_000_000:
        return "different-duration"
    return "match" if pixels == reference_pixels[name, t] else "different-pixels"


def verify_trial(row, times, reference_pixels):
    name, single = row["file"], row["mode"] == "single"
    check(row["target_ms"] == str(times[-1]), name, times)
    failed = row["last"] == "timeout"
    samples = json.loads(row["samples"])
    check(isinstance(samples, list), name, times)
    if single:
        check(row["decoder"] == "libde265dec" and {row["invalid_size"], row["map_error"]} <= {"0", "1"},
              "cold trace", row)
        check(row["phase"] in ("preroll", "seek", "sample", "drain", "stop", "done"), "phase", row)
        check(failed or row["phase"] == "done", "unfinished trial", row)
        observed = classify(samples[0], name, times[0], reference_pixels) if samples else ""
        # Preroll failure returns before the sample trace is emitted.
        check(row["observed"] == ("" if observed == "no-preroll" else observed), "trace", row)
    else:
        check(not any(row[k] for k in ("phase", "observed", "decoder", "invalid_size", "map_error")),
              "ordered trial must not change the player commands", row)
    if failed:
        # No completed JSON timeline. A cold trace can contain a sample before shutdown.
        check(not row["timeline"] and len(samples) <= int(single), "deadline", row)
        return ["timeout"] * len(times)
    results = [classify(value, name, t, reference_pixels) for value, t in zip(samples, times, strict=True)]
    check(row["timeline"] == " ".join(results) and row["last"] == results[-1], "classification", row)
    return results


def summarize(folder, controls_folder=None):
    pixels = reference(folder)
    controls_folder = controls_folder or folder
    sdk = {r["arch"]: r["decoder_sha256"] for r in read(controls_folder, "sdk-linux")}
    local = {r["provider"]: r["decoder_sha256"] for r in read(controls_folder, "gst-entry-paired")}
    providers = set(PROVIDERS)
    required = set(product(CASES, PROVIDERS, range(1, 17)))
    output = io.StringIO()
    writer = csv.writer(output, lineterminator="\n")
    writer.writerow(["host", "plugin", "provider", "file", "mode", "target_ms", "trials",
                     *OUTCOMES, "stop_timeout", "matched_before_timeout"])
    for host in ("x86_64", "aarch64", "local"):
        arch = "x86_64" if host == "local" else host
        cold = read(controls_folder, "gst-entry-local" if host == "local" else "gst-entry-first")
        controls = {(r["file"], r["trial"]): r for r in cold if r["arch"] == arch}
        seen, builds, stats = set(), {}, {}
        for row in read(folder, "gst-tail-" + host):
            name, mode, provider = row["file"], row["mode"], row["provider"]
            number = int(row["trial"])
            identity = ((name, mode), provider, number)
            check(identity in required and identity not in seen, host, identity)
            seen.add(identity)
            baseline = controls[name, row["trial"]]
            check(row["arch"] == arch and row["plugin"] == baseline["decoder_plugin"] and
                  row["input_sha256"] == baseline["input_sha256"], host, identity, "input")
            first = PROVIDERS[0] if number % 2 else PROVIDERS[1]
            check(row["position"] == ("1" if provider == first else "2"), host, identity, "order")
            decoder = row["decoder_sha256"]
            check(re.fullmatch("[0-9a-f]{64}", decoder) and builds.setdefault(provider, decoder) == decoder,
                  host, provider, decoder)
            if host == "local":
                check(local[provider] == decoder, host, provider, decoder)
            elif provider == "libde265-rs":
                check(sdk[arch] == decoder, host, provider, decoder)
            check(row["direct_frames"] == "128" and row["direct_sha256"] == RESET, host, identity, "reset")
            times = TIMES if mode == "ordered" else (120 if name == "switch.mov" else 440,)
            results = verify_trial(row, times, pixels)
            for t, state in zip(times, results, strict=True):
                key = (host, row["plugin"], provider, name, mode, t)
                count = stats.setdefault(key, Counter())
                count[state] += 1
                if state == "timeout":
                    count["stop"] += row["phase"] == "stop"
                    count["observed"] += row["observed"] == "match"
        check(seen == required and builds.keys() == providers and len(set(builds.values())) == 2, host)
        check(len(stats) == 38, host, "incomplete panel")
        for key, count in sorted(stats.items()):
            values = [count[k] for k in OUTCOMES]
            check(sum(values) == 16, host, key, values)
            writer.writerow([*key, 16, *values, count["stop"], count["observed"]])
    return output.getvalue().encode("utf-8")


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path, help="P24 CSV folder alongside the P23 reference")
    parser.add_argument("--check", action="store_true", help="compare instead of writing the summary")
    parser.add_argument("--controls", type=Path, help="separate P24 input and decoder fingerprints")
    args = parser.parse_args()
    report = args.folder / "gst-tail-summary.csv"
    content = summarize(args.folder, args.controls)
    if args.check:
        check(report.read_bytes() == content, report, "stale summary")
    else:
        report.write_bytes(content)
    print("672 player processes, 1,824 requested timestamps, 114 results by host and timestamp")


if __name__ == "__main__":
    main()
