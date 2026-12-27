# SPDX-License-Identifier: LGPL-3.0-or-later
"""Attach P13.4 review decisions to the original 369-entry cohort only."""
import csv
from dataclasses import replace
import hashlib
import io
from pathlib import Path
import re

from catalog import API, ROOT, loc

COHORT = "49ad78ff5392a531c70cd60ac08529b738358bec5b360580bd9196a326f3aca4"
BASE = ROOT / "docs"
EVIDENCE = {
    "contract": "benchmarks/c-api/p134_contract.cc docs/p134-contract.csv",
    "limits": "benchmarks/c-api/p134_limits.c docs/p134-limits.csv",
    "plugins": "benchmarks/c-api/p134_plugins.c benchmarks/c-api/p134_plugins.sh docs/p134-plugins.csv",
    "tracks": "benchmarks/c-api/p134_tracks.c benchmarks/c-api/p134_tracks.py docs/p134-tracks.csv",
}


def imports():
    with (BASE / "p134-imports.csv").open() as f:
        raw = list(csv.DictReader(f))
    by_name = {r["symbol"]: r["clients"] for r in raw}
    if len(raw) != 369 or hashlib.sha256("\n".join(sorted(by_name)).encode()).hexdigest() != COHORT:
        raise ValueError("Expected the P13.3 cohort of 369 distinct partial symbols")
    return by_name


def executed(clients):
    with (BASE / "p134-calls.csv").open() as f:
        rows = list(csv.DictReader(f))
    if [r["symbol"] for r in rows] != list(clients):
        raise ValueError("Executed symbols must match the reviewed cohort in order")
    paired = {}
    for row in rows:
        name = row["symbol"]
        upstream = set(row["upstream"].split()) | set(row["upstream_optional"].split())
        common = upstream & set(row["rust"].split())
        if not common:
            raise ValueError(f"Missing paired execution for {name}")
        paired[name] = " ".join(sorted(common))
    return paired


def apply(rows):
    clients = imports()
    calls = executed(clients)
    with Path(__file__).with_name("p134.tsv").open() as f:
        decisions = list(csv.reader(f, delimiter="\t"))[1:]
    by_name = {r.name: i for i, r in enumerate(rows) if r.kind == "C 函数"}
    if len(decisions) != len(clients) or {s[0] for s in decisions} != clients.keys():
        raise ValueError("Missing or duplicate P13.4 decision")
    for name, status, note in decisions:
        i = by_name[name]
        old = rows[i]
        if old.implementation != "部分实现" or not note:
            raise ValueError(f"Review scope mismatch for {name}")
        closed = status == "已验证"
        extra = [paths for test, paths in EVIDENCE.items() if "p134-" + test in calls[name]]
        if not clients[name] or (closed and not extra) or status not in ("已验证", "局部验证"):
            raise ValueError(f"No client evidence for {name}")
        evidence = [old.evidence, "docs/c-review.csv docs/p134-imports.csv docs/p134-calls.csv", *extra]
        rows[i] = replace(old, implementation="已实现" if closed else old.implementation,
                          verification=status, gap="P13.4 " + note + (" " + old.gap if not closed else ""),
                          evidence=" ".join(evidence))


def anchors(data, names):
    # C++ definitions, including compile-time alternatives and the 11
    # component accessor macro instantiations in this pinned release.
    upstream = {n: [] for n in names}
    for path, source in sorted(data.items()):
        if not (path.startswith(API) and path.endswith(".cc") or path == "libheif/init.cc"):
            continue
        for m in re.finditer(r"(?m)^[\w* ]*?\b(heif_\w+)\s*\([^;{}()]*?\)\s*\{", source):
            if m[1] in names:
                upstream[m[1]].append(loc(path, source.count("\n", 0, m.start(1)) + 1))
        for m in re.finditer(r"(?m)^heif_image_get_component_X\((\w+),", source):
            for suffix in ("", "_readonly"):
                name = "heif_image_get_component_" + m[1] + suffix
                if name in names:
                    upstream[name].append(loc(path, source.count("\n", 0, m.start()) + 1))
    rust = {}
    for path in sorted((ROOT / "crates/heif-capi/src").rglob("*.rs")):
        for i, line in enumerate(path.read_text().splitlines(), 1):
            # A function definition or a symbol argument of an export macro.
            for name in re.findall(r"(?:\bfn |!\(\s*|^\s*)(heif_\w+)(?=[,(]|$)", line):
                if name not in names or (name + "(" in line and "fn " + name not in line):
                    continue
                if name in rust:
                    raise ValueError(f"Ambiguous Rust definition for {name}")
                rust[name] = loc(path.relative_to(ROOT), i)
    absent = {n for n in names if not upstream[n] or n not in rust}
    if absent:
        raise ValueError(f"Check source anchors: {sorted(absent)}")
    return upstream, rust


def render(rows, data):
    clients = imports()
    calls = executed(clients)
    upstream, rust = anchors(data, clients)
    buf = io.StringIO()
    w = csv.writer(buf, lineterminator="\n")
    w.writerow("模块 符号 原版声明 原版实现 Rust实现 客户端动态引用 双侧实际调用客户端 实现状态 验证状态 P13.4复核范围与边界".split())
    for r in rows:
        if r.name in clients:
            w.writerow([r.group, r.name, r.origin, " ".join(upstream[r.name]), rust[r.name],
                        clients[r.name], calls[r.name], r.implementation, r.verification,
                        r.gap.removeprefix("P13.4 ").split("。")[0]])
    return buf.getvalue()
