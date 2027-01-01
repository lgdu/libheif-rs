#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare changes of hvcC with the original P25 pad probes. Never replace their results."""
from argparse import ArgumentParser
from collections import Counter, defaultdict
import csv
from hashlib import sha256
import io
from itertools import product
import json
from pathlib import Path
import re
from shutil import copyfile
from tempfile import TemporaryDirectory

import negotiation_report
import tail_report

from negotiation_report import CONFIGS, HOSTS
from tail_report import EXPORTS, PROVIDERS, RESET, check, read


def expected_pair(folder):
    row, = (r for r in read(folder, "../p23/p232-switch")
            if (r["case"], r["mode"], r["cut"]) == ("pair", "stsd", "flat"))
    check(row["ffmpeg_frames"] == row["ffmpeg_pixels"] == row["ffmpeg_times"] == row["frames"] == "4",
          "missing FFmpeg reference")
    return row


def host_rows(folder, host):
    expected = expected_pair(folder)
    probe = {(r["provider"], int(r["trial"]), int(r["target_ms"])): r
             for r in read(folder, "gst-negotiation-" + host)
             if r["file"] == EXPORTS[0] and r["target_ms"] in ("80", "160")}
    checks, outcomes = {}, {}
    packets, pixels = {}, {}
    counts = defaultdict(Counter)
    for row in read(folder, "gst-caps-" + host):
        dec, trial = row["provider"], int(row["trial"])
        ms, n, source = int(row["target_ms"]), int(row["packets"]), row["source"]
        k = dec, trial, ms, n, source
        check(k not in checks, "duplicate caps observation", k)
        natural = probe[dec, trial, ms]
        check(all(row[f] == natural[f] for f in ("arch", "file", "plugin", "provider", "position",
                  "input_sha256", "decoder_sha256", "direct_sha256")), host, k, "input differs")
        old = source == "previous"
        small, large = CONFIGS["small"], CONFIGS["large"]
        current, previous = (small, large) if ms == 160 else (large, small)
        check(row["expected_config"] == natural["expected_config"] == current and
              row["config"] == (previous if old else current) and
              row["next_config"] == (previous if n == 4 else "") and
              row["direct_sha256"] == RESET, host, k, "caps or direct control")
        encoded = row["packet_sha256"].split()
        check(len(encoded) == n and encoded[0].startswith(natural["expected_packet"]), k, "sample selection")
        for offset, packet in enumerate(encoded):
            ix = (ms // 40 + offset) % 4
            check(re.fullmatch("[0-9a-f]{64}", packet) and packets.setdefault(ix, packet) == packet,
                  k, "changed packet")
        output = json.loads(row["samples"])
        check(row["closed"] == "1" and row["status"] in ("error", "eos") and
              bool(row["error"]) == (row["status"] == "error"), host, k)
        check(isinstance(output, list) and len(output) <= n, host, k)
        for j, sample in enumerate(output):
            check(isinstance(sample, list) and len(sample) == 6 and
                  re.fullmatch("[0-9a-f]{64}", sample[0]) and all(type(v) is int for v in sample[1:]), k)
            if not old:
                t = ms + j * 40
                ix = t // 40 % 4
                check(sample[1:] == [t*1000000, 40000000, 128, 128 if ix < 2 else 256, t*1000000] and
                      pixels.setdefault(ix, sample[0]) == sample[0], host, k, "wrong current frame")
        if not old:
            check(len(output) == n and row["status"] == "eos", k, "short current pair")
        checks[k] = output
        outcomes[k] = row["first"], row["status"]
        if not old:
            check(outcomes[k] == ("match", "eos"), host, k)
    check(set(checks) == set(product(PROVIDERS, (1, 2), (80, 160), (2, 4), ("current", "previous"))),
          host, "incomplete caps experiment")
    # Independent packet and decoded-plane signatures from the four-frame P23 case.
    for data, label in ((packets, "packet_sha256"), (pixels, "native_sha256")):
        check(sha256("".join(data[i] for i in range(4)).encode()).hexdigest() == expected[label],
              host, "P23 control changed", label)
    for (dec, trial, ms, n, source), output in checks.items():
        natural = probe[dec, trial, ms]
        control = checks[dec, trial, ms, n, "current"]
        stat = counts[host, natural["plugin"], dec, ms, n]
        if source == "current":
            stat["current"] += 1
            continue
        if not output:
            first = "no-output"
        elif output == control[2:] and n == 4:
            first = "different-time"
        elif (len(output) == n and output[2:] == control[2:] and all(
                a[1:4] == b[1:4] and a[4] + b[4] == 384 and a[5] == b[5] and a[0] != b[0]
                for a, b in zip(output[:2], control[:2], strict=True))):
            first = "different-size"
        else:
            check(output == control, host, dec, ms, n, "unexpected stale output")
            first = "match"
        check(outcomes[dec, trial, ms, n, source] == (first, "eos" if output else "error"),
              host, dec, ms, n, "stale verdict")
        stat[first] += 1
        if natural["demux_matches"] == "0":
            check(natural["demux_config"] == CONFIGS["large" if ms == 160 else "small"],
                  host, dec, ms, "unexpected demux config")
            stat["observed_previous"] += 1
            if output:
                sample = output[0]
                observed = (natural["got_yuv"], natural["presented_ns"], natural["duration_ns"],
                            natural["size"], natural["actual_ms"])
                actual = (sample[0], str(sample[1]), str(sample[2]), f"{sample[3]}x{sample[4]}",
                          str(sample[5] // 1000000))
                stat["same_as_seek"] += int(observed == actual)
    return counts


def summarize(folder):
    out = io.StringIO()
    writer = csv.writer(out, lineterminator="\n")
    fields = ["current", "match", "different-size", "different-time", "no-output",
              "observed_previous", "same_as_seek"]
    writer.writerow(["host", "plugin", "provider", "target_ms", "packets", *fields])
    for host in HOSTS:
        for key, results in sorted(host_rows(folder, host).items()):
            writer.writerow([*key, *(results[f] for f in fields)])
    return out.getvalue().encode("utf-8")


def repeat(folder, experiment="control"):
    """Verify the two other reports in each supplementary ZIP as a separate trial."""
    out = io.StringIO()
    writer = csv.writer(out, lineterminator="\n")
    values = ("trials", "match", "different-time", "different-size", "different-duration",
              "different-pixels", "no-output", "no-preroll", "no-sample", "timeout")
    writer.writerow(["host", "experiment", *values, "shutdown_timeout"])
    with TemporaryDirectory() as temp:
        stage = Path(temp) / "reports"
        stage.mkdir()
        ref = stage.parent / "p23"
        ref.mkdir()
        for name in ("p232-entry.csv", "p232-switch.csv"):
            copyfile(folder.parent / "p23" / name, ref / name)
        # The historical checks run three hosts at once. Use the original
        # local control for validation only. Two hosts produced new data.
        for name, host in product(("tail", "negotiation"), HOSTS):
            src = f"gst-{name}-" + ("" if host == "local" else experiment + "-") + host + ".csv"
            copyfile(folder / src, stage / f"gst-{name}-{host}.csv")
        if experiment == "trace":
            for host in HOSTS:
                if host != "local":
                    copyfile(folder / f"gst-caps-trace-{host}.csv", stage / f"gst-caps-{host}.csv")
                    check(host_rows(stage, host) == host_rows(folder, host), host, "hvcC repeat changed")
        for mode, summary in (("tail", tail_report.summarize(stage, folder.parent / "p24")),
                              ("negotiation", negotiation_report.summarize(stage))):
            rows = list(csv.DictReader(io.StringIO(summary.decode("utf-8"))))
            for host in ("x86_64", "aarch64"):
                totals = Counter()
                for row in rows:
                    if row["host"] == host:
                        for name in (*values, "shutdown_timeout"):
                            key = "stop_timeout" if mode == "tail" and name == "shutdown_timeout" else name
                            totals[name] += int(row.get(key, 0))
                check(totals["trials"] == (608 if mode == "tail" else 92) ==
                      sum(totals[k] for k in values[1:]), host, mode, totals)
                writer.writerow([host, mode, *(totals[k] for k in values), totals["shutdown_timeout"]])
    return out.getvalue().encode("utf-8")


def requests(folder, host):
    """Recompute delivered samples. Diagnostic log phases do not change the verdict."""
    controls = {r["provider"]: r for r in read(folder, "gst-caps-" + host)}
    pixels = tail_report.reference(folder)
    wanted = set(product(PROVIDERS, ("0", "1"), range(1, 33)))
    counts = defaultdict(Counter)
    for r in read(folder, "gst-entry-80-" + host):
        dec, pads, trial = r["provider"], r["pad_probes"], int(r["trial"])
        check((dec, pads, trial) in wanted, host, dec, pads, trial)
        wanted.remove((dec, pads, trial))
        check(all(r[k] == controls[dec][k] for k in ("arch", "plugin", "file", "input_sha256",
                                                       "decoder_sha256", "direct_sha256")), host, dec, trial)
        check(r["target_ms"] == "80" and r["position"] == str(1 + (PROVIDERS.index(dec) + trial - 1) % 2),
              host, dec, trial)
        sample = json.loads(r["sample"])
        status = "no-sample" if sample is None else tail_report.classify(sample, EXPORTS[0], 80, pixels)
        check(r["observed"] == status and r["closed"] in ("0", "1") and
              (r["phase"] == "done") == (r["closed"] == "1"), host, trial, status)
        count = counts[host, r["plugin"], dec, pads]
        count["trials"] += 1
        count[status] += 1
        count["closed"] += int(r["closed"])
        for when in ("before", "after"):
            for issue in ("short_buffer", "map_error"):
                k = f"{when}_{issue}"
                check(r[k] in ("0", "1"), k)
                count[k] += int(r[k])
        if r["before_short_buffer"] == r["before_map_error"] == "1" and status == "no-output":
            count["miss_with_map_error"] += 1
        if pads == "1":
            check("80" in r["demux_pts"].split() and r["demux_config"] == CONFIGS["large"] and
                  r["demux_packet"] == negotiation_report.PACKETS[False, 2], host, trial, "wrong target")
            count["correct_demux"] += 1
            if "80" in r["decoder-sink_pts"].split():
                count["to_decoder"] += 1
                # The parser may also supply parameter sets with the access unit.
                packets = {negotiation_report.PACKETS[inline, 2] for inline in (False, True)}
                check("80" in r["parser-src_pts"].split() and
                      r["decoder-sink_packet"] == r["parser-src_packet"] in packets and
                      r["decoder-sink_config"] == r["parser-src_config"] != "", host, trial, "decoder input")
            else:
                check(not r["decoder-sink_packet"] and not r["decoder-sink_config"],
                      host, trial, "unexpected decoder input")
            if "80" in r["decoder-src_pts"].split():
                count["from_decoder"] += 1
                check(r["dimensions"] == "128x256" and pixels[EXPORTS[0], 80].startswith(r["decoder-src_packet"])
                      and len(r["decoder-src_packet"]) == 16, host, trial, "decoder output")
            else:
                check(not r["decoder-src_packet"] and not r["dimensions"], host, trial, "unexpected frame")
        else:
            check(not any(v for k, v in r.items() if k.startswith(("demux_", "decoder-", "parser-src_"))
                          or k == "dimensions"), host, trial, "unexpected pad probe")
    check(not wanted, host, "missing cold trials")
    return counts


def traces(folder):
    out = io.StringIO()
    writer = csv.writer(out, lineterminator="\n")
    fields = ("trials", "match", "no-output", "before_short_buffer", "before_map_error",
              "after_short_buffer", "after_map_error", "miss_with_map_error", "closed",
              "correct_demux", "to_decoder", "from_decoder")
    writer.writerow(["host", "plugin", "provider", "pad_probes", *fields])
    for host in HOSTS:
        for key, c in sorted(requests(folder, host).items()):
            check(c["match"] + c["no-output"] == c["trials"], host, "unexpected outcome", c)
            writer.writerow([*key, *(c[k] for k in fields)])
    return out.getvalue().encode("utf-8")


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    for label, data in (("caps", summarize(args.folder)), ("control", repeat(args.folder)),
                        ("entry-80", traces(args.folder)), ("trace", repeat(args.folder, "trace"))):
        dest = args.folder / f"gst-{label}-summary.csv"
        if args.check:
            check(dest.read_bytes() == data, "stale summary", dest)
        else:
            dest.write_bytes(data)
    print("96 fixed-packet controls and 384 cold starts checked against P23 and the P25 seek observations")
