#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check cold starts separately from foreground resumes. No physical device inference."""

import re

from p219_report import require
from p225_mobile import HASH, marker_count


def android(log):
    # Check per-launch ordering. One cold restart must never be counted twice.
    events = [
        "Resumed grid displayed",
        "Saved grid source",
        "Background preview released",
        "New process restored grid request",
        f"Restored grid displayed 8064x6048 {HASH}",
    ]
    launches = {}
    for key, text in re.findall(r"HeifExample:\s+([0-9a-f]{32}) (.+)", log):
        if text.rstrip() in events:
            launches.setdefault(key, []).append(text.rstrip())
    require(list(launches.values()) == [events, events], "wrong Android restart or image")
    marker_count(log, "Android background trim and cold restart passed", 2)


def ios(log):
    require(
        "using sysroot" not in log and "no platform load command" not in log,
        "Apple SDK, object platform or linker mismatch",
    )
    expected = []
    for form in ("dynamic", "static"):
        expected.extend(
            [
                f"resumed 8064x6048 {HASH}",
                "released preview",
                f"UIKit {form} cancellation and foreground recovery passed",
                f"restored 8064x6048 {HASH}",
                f"UIKit {form} injected warning and cold restart passed",
                f"iOS simulator {form} passed",
            ]
        )
    observed = [k for line in log.splitlines() for k in set(expected) if line.rstrip().endswith(k)]
    require(observed == expected, "missing or out-of-order iOS cold restart")


def checked(rows, android_log, ios_log):
    android(android_log)
    ios(ios_log)
    for row in rows:
        exercised = row["result"] == "ran" and row["foreground"] == "displayed"
        yield dict(
            row,
            large_grid=HASH if exercised else row["large_grid"],
            pressure=("background-trim" if row["platform"] == "android" else "injected-delegate")
            if exercised
            else "",
            cold_restart=HASH if exercised else "",
        )
