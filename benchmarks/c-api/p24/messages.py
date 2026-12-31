# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare error strings while current and immutable warning snapshots after retries."""

import csv
from hashlib import sha256
from itertools import product
import os
from pathlib import Path
import subprocess

from common import WORK, ROOT, DATA, LIBS, check
from panels import save


def execute(lib, *args, query=None):
    env = dict(os.environ, LD_LIBRARY_PATH=f"{lib}:{os.environ['LD_LIBRARY_PATH']}")
    return subprocess.run(
        [WORK / "messages", lib / "libheif.so.1", *map(str, args)],
        cwd=WORK, env=env, input=query, capture_output=True, text=True,
        check=True, timeout=30,
    ).stdout.splitlines()


def catalogue():
    with (ROOT / "docs/c-abi-layout.csv").open() as f:
        enums = [r for r in csv.DictReader(f) if r["kind"] == "constant"]

    def values(name):
        return sorted({int(r["value"]) for r in enums if r["declaration"] == name})

    pairs = list(product(values("heif_error_code"), values("heif_suberror_code")))
    check(len(pairs) == 1106)
    query = "".join(f"{a} {b}\n" for a, b in pairs)
    ref, plugins, builtin = [
        execute(lib, "catalogue", query=query)
        for lib in (*LIBS.values(), Path(os.environ["P24_BUILTIN"]))
    ]
    check(ref == builtin and len(ref) == len(pairs) + 3, "built-in decoder messages")
    check(ref[:3] == plugins[:3] == [f"2/{i}\tUnknown error" for i in (133, 134, 135)])
    rows = []
    for (code, sub), up, rs in zip(pairs, ref[3:], plugins[3:], strict=True):
        different = code != 0 and sub == 6003
        check(up.startswith(f"{code}/{sub}\t") and different == (up != rs), up, rs)
        if different:
            check(up.endswith(": Support for this compression format has not been built in"), up)
            check(rs == up.split(": ", 1)[0] + ": No decoding plugin installed for this compression format", rs)
        rows.append((code, sub, up.split("\t")[1], rs.split("\t")[1]))
    save("catalogue", "code subcode upstream_and_builtin rust_plugin_loading", rows)


def layers():
    rows = []
    for codec, mask, rgb, correct in product(("heic", "avif"), range(8), range(2), range(2)):
        spec = (codec, mask, rgb, correct)
        up, rs = [
            execute(lib, DATA / f"clap_cropped.{codec}", mask, rgb, correct)
            for lib in LIBS.values()
        ]
        check(up == rs, spec, up, rs)
        status, lists = {}, {}
        for line in up:
            if line.startswith("status\t"):
                _, i, code, message = line.split("\t")
                status[int(i)] = code
                check(message, spec)
            elif line.startswith("list\t"):
                _, i, n = line.split("\t")
                current = int(i)
                lists[current] = (int(n), [])
            else:
                lists[current][1].append(line)
        strict = "2/135" if codec == "heic" and mask & 4 else "0/0"
        check(status == {0: "0/0", 1: strict, 2: strict, 3: "0/0"}, spec, status)
        check(lists[0][0] >= 3 and lists[0][1][-3:] == [
            "2/128\tInvalid input: Invalid fractional number",
            "7/100\tDecoder plugin generated an error: Unexpected end of file",
            "2/128\tInvalid input: Invalid fractional number",
        ], spec)
        for attempt in range(4):
            if status[attempt] != "0/0":
                check(attempt not in lists and attempt+10 not in lists)
                continue
            count, warnings = lists[attempt]
            check(count == len(warnings) and lists[attempt] == lists[attempt+10], spec, attempt)
        digest = sha256("\n".join(up).encode()).hexdigest()
        rows.append((*spec, lists[0][0], strict, lists[3][0], len(lists), digest))
    save("messages", "codec mask rgb autocorrect first strict retry snapshots identical_sha256", rows)


if __name__ == "__main__":
    catalogue()
    layers()
