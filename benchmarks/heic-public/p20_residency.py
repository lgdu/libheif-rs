# SPDX-License-Identifier: LGPL-3.0-or-later
"""Shared schema for the separate, unscored Linux C client snapshots."""
from p20_goals import require

KEY = ("arch", "codec", "source", "path", "cpus")
STAGES = dict(zip(b"ELIRHP", ("entry", "init", "input", "read", "handle", "pixels"), strict=True))
ENGINES = ("original", "rust")
BUCKETS = ("anonymous", "heif", "decoders", "encoders", "other")
SIZES = [key+"_kib" for key in BUCKETS]


def check_stages(row, data):
    """Validate a matched pair. Return only the bucket sizes, in checkpoint order."""
    expected = [(engine, step) for engine in ENGINES for step in STAGES.values()]
    require(len(data) == len(expected), "incomplete residency snapshots")
    result = {engine: [] for engine in ENGINES}
    for snapshot, (engine, step) in zip(data, expected, strict=True):
        require(all(snapshot[k] == row[k] for k in KEY)
                and snapshot["engine"] == engine and snapshot["stage"] == step,
                "unexpected residency checkpoint")
        require(snapshot.keys() == {*KEY, *SIZES, "engine", "stage", "total_kib"},
                "unexpected residency fields")
        sizes = [int(snapshot[k]) for k in SIZES]
        require(min(sizes) >= 0 and min(int(snapshot[k]) for k in ("heif_kib", "anonymous_kib")) > 0
                and sum(sizes) == int(snapshot["total_kib"]), "inconsistent mapping sizes")
        result[engine].append(sizes)
    return result
