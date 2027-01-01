#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Reduce mobile consumer logs to outcomes. Retain no identifiers or application logs."""

import argparse
from pathlib import Path
import re

from p219_report import require, write

HASH = "100fa22a39ccee22"
RETRY = f"retry 8064x6048 {HASH} tiles=192 polls=192"
CPP = f"libde265 8064x6048 {HASH}"


def outcome(platform, target, arch, form, client, version, result, check="", cancel="", resume=""):
    return dict(
        platform=platform,
        target=target,
        arch=arch,
        form=form,
        client=client,
        version=version,
        result=result,
        large_grid=check,
        cancel=cancel,
        foreground=resume,
    )


def marker_count(log, marker, count):
    found = sum(line.rstrip().endswith(marker) for line in log.splitlines())
    require(found == count, f"{marker}: expected {count} lines, got {found}")


def common(log, version, revision):
    prepared = re.findall(r"Prepared libheif-rs-\S+ at [0-9a-f]{40} and libde265-rs v\S+", log)
    require(
        prepared == [f"Prepared libheif-rs-{version} at {revision} and libde265-rs v0.1.2"],
        "need one preparation with the requested core and HEVC decoder",
    )
    for marker in (RETRY, CPP):
        marker_count(log, marker, 2)


def android(log, version, *, recreate=False):
    require(
        "x86_64 API 35 page size" in log and "x86_64 shared and static C/C++ replay passed" in log,
        "missing Android native tests",
    )
    marker_count(log, "Android activity cancellation and foreground recovery passed", 2)
    require(
        "libheif-rs-0.2.0-android.aar: OK" in log
        and "Kotlin consumer with published v0.2.0 passed" in log,
        "missing published Android AAR control",
    )
    # The two app launches must each report their own events in order.
    patterns = [
        "Kotlin, JNI and both Prefab providers passed",
        "Grid ready for background",
        "Background cancelled request",
        "Resumed grid displayed",
    ]
    if recreate:
        patterns[:0] = ["Recreating activity after fixture checks", "Reused completed fixture checks"]
    events = re.findall(r"HeifExample:\s+([0-9a-f]{32}) (.+)", log)
    events = [(key, text.rstrip()) for key, text in events if text.rstrip() in patterns]
    require([text for _, text in events] == patterns * 2, "missing or out-of-order Android events")
    require(
        len(set(k for k, _ in events)) == 2
        and all(len(set(k for k, _ in events[i:i + len(patterns)])) == 1 for i in (0, len(patterns))),
        "stale Android events",
    )
    for form in ("shared", "static"):
        yield outcome("android", "emulator", "x86_64", form, "C/C++", version, "ran", HASH, "tile-retry")
        yield outcome("android", "device", "aarch64", form, "C/C++", version, "linked-only")
    for tag, method in [(version, "signal"), ("0.2.0", "adapter")]:
        yield outcome(
            "android",
            "emulator",
            "x86_64",
            "shared",
            "Kotlin+JNI",
            tag,
            "ran",
            "bitmap-samples",
            method,
            "displayed",
        )


def ios(log, version):
    # verify.sh runs dynamic first. The Swift marker appears twice because
    # tee prints it and grep then confirms it. Require one native run per
    # bundle, even when totals happen to match across a combined log.
    swift = "Swift reader passed"
    single = [swift, swift, RETRY, CPP, "resumed 8064x6048 " + HASH]
    expected = []
    for form in ("dynamic", "static"):
        expected.extend([*single, f"UIKit {form} cancellation and foreground recovery passed"])
    labels = set(expected)
    observed = [tag for line in log.splitlines() for tag in labels if line.rstrip().endswith(tag)]
    require(observed == expected, "missing, duplicate or out-of-order iOS consumer runs")
    for form in ("static", "dynamic"):
        for target, arch, triple in [
            ("device", "arm64", "aarch64-apple-ios"),
            ("simulator", "arm64", "aarch64-apple-ios-sim"),
            ("simulator", "x86_64", "x86_64-apple-ios"),
        ]:
            marker_count(log, f"{form} {triple} C / C++ / Swift clients linked", 1)
            # No runtime claim follows just from linking a device or Intel slice.
            ran = triple == "aarch64-apple-ios-sim"
            yield outcome(
                "ios",
                target,
                arch,
                "shared" if form == "dynamic" else form,
                "C/C++/Swift",
                version,
                "ran" if ran else "linked-only",
                HASH if ran else "",
                "tile-retry+token" if ran else "",
                "displayed" if ran else "",
            )


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    for option in ("android-log", "ios-log", "output"):
        cli.add_argument("--" + option, type=Path, required=True)
    cli.add_argument("--revision", required=True)
    cli.add_argument("--restart", action="store_true", help="require P23 cold restart checks")
    cli.add_argument("--recreate", action="store_true", help="require Android Activity recreation in both clients")
    cli.add_argument("--version", default="0.3.0")
    args = cli.parse_args()
    require(re.fullmatch("[0-9a-f]{40}", args.revision), "need an exact revision")
    rows = []
    for parse, path in [(android, args.android_log), (ios, args.ios_log)]:
        log = path.read_text(encoding="utf-8", errors="replace")
        common(log, args.version, args.revision)
        rows.extend(parse(log, args.version, **({"recreate": args.recreate} if parse is android else {})))
    if args.restart:
        from p231_mobile import checked

        rows = list(checked(rows, args.android_log.read_text(), args.ios_log.read_text()))
    args.output.mkdir(exist_ok=True, parents=True)
    write(args.output, "mobile", rows)


if __name__ == "__main__":
    main()
