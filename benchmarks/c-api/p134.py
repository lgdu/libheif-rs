# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check real client imports separately from runtime comparisons, on each Linux host."""
import argparse
from collections import defaultdict
import csv
import hashlib
from pathlib import Path
import subprocess

from compare import require
from release_report import ARCHES, DOCS, read

# Sorted names of the partial stable entries at 75fa08b, with LF separators.
SCOPE = "49ad78ff5392a531c70cd60ac08529b738358bec5b360580bd9196a326f3aca4"
CLIENTS = """
contract client options reader limits warnings stream progress metadata relations profiles consumer
writable encoders write_controls encode_parameters encode-c encode-cpp author author-cpp derived
derived-cpp areas brands display display-cpp sequence annotations components plugins wrappers
p134-contract p134-tracks/c p134-tracks/cxx p134-plugins/c p134-plugins/cpp p134-limits
""".split()


def write(path, header, rows):
    with path.open("w", newline="") as f:
        w = csv.writer(f, lineterminator="\n")
        w.writerow(header.split())
        w.writerows(rows)


def imports(work):
    with (DOCS.parent / "tools/compatibility/p134.tsv").open() as f:
        names = sorted(r["条目"] for r in csv.DictReader(f, delimiter="\t"))
    digest = hashlib.sha256("\n".join(names).encode()).hexdigest()
    require(len(set(names)) == 369 and digest == SCOPE, "review cohort changed")
    used = defaultdict(list)
    for client in CLIENTS:
        output = subprocess.check_output(["nm", "-D", "-u", str(work / client)], text=True)
        for line in output.splitlines():
            fields = line.split()
            if len(fields) == 2 and fields[0] == "U" and fields[1].startswith("heif_"):
                used[fields[1]].append(client)
    for name in names:
        require(used[name], f"no reference in linked clients: {name}")
    write(work / "p134-imports.csv", "symbol clients", [(n, " ".join(used[n])) for n in names])


def verify(folder):
    # Use the same two providers per platform. libaom may produce different
    # valid encodings across architectures, so compare hashes within a host.
    counts = {}
    for table in ("imports", "tracks", "contract", "limits"):
        name = f"p134-{table}.csv"
        rows = read(folder / name)
        require(rows == read(DOCS / name), f"changed {table} comparisons")
        counts[table] = len(rows)
    tracks = read(folder / "p134-tracks.csv")
    require(all(r["result"] == "equal" for r in tracks), "different track observations")
    counts["frames"] = sum(int(r["frames"]) for r in tracks)
    plugins = read(folder / "p134-plugins.csv")
    groups = defaultdict(set)
    for r in plugins:
        key = tuple(r[k] for k in ("writer", "reader", "client"))
        groups[key].add(tuple(r[k] for k in ("input", "mode", "colorspace", "chroma", "layout_pixels_sha256")))
    expected = {(w, r, c) for w in ("extra", "rust") for r in ("extra", "rust") for c in ("c", "cpp")}
    require(groups.keys() == expected and len(plugins) == 272, "incomplete plugin clients")
    reference = groups["extra", "extra", "c"]
    require(len({(s[0], s[1]) for s in reference}) == 34 and
            all(cases == reference for cases in groups.values()), "changed plugin output")
    counts["plugins"] = len(plugins)
    return counts


def check_calls(folder):
    rows = read(folder / "p134-calls.csv")
    require([r["symbol"] for r in rows] == [r["symbol"] for r in read(DOCS / "p134-imports.csv")],
            "changed order, missing or duplicate call record")
    permitted = set(CLIENTS) | {"aom-plugins/client", "relation_cases/consumer", "relation_cases/relations"}
    for row in rows:
        upstream = set(row["upstream"].split()) | set(row["upstream_optional"].split())
        rust = set(row["rust"].split())
        require((upstream | rust) <= permitted, f"unknown client for {row['symbol']}")
        require(upstream & rust,
                f"no common client executed {row['symbol']}")
    return len(rows)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    mode = p.add_mutually_exclusive_group(required=True)
    mode.add_argument("--work", type=Path)
    mode.add_argument("--compare", type=Path)
    p.add_argument("--output", type=Path)
    args = p.parse_args()
    if args.work:
        imports(args.work)
        print(verify(args.work))
    else:
        if args.output is None:
            p.error("--compare requires --output")
        args.output.mkdir(parents=True, exist_ok=True)
        results = {arch: verify(args.compare / f"reports-{arch}") for arch in ARCHES}
        for arch in ARCHES:
            results[arch]["called"] = check_calls(args.compare / f"reports-{arch}")
        write(args.output / "p13-review.csv", "arch " + " ".join(results[ARCHES[0]]),
              [(arch, *counts.values()) for arch, counts in results.items()])


if __name__ == "__main__":
    main()
