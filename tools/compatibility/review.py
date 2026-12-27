# SPDX-License-Identifier: LGPL-3.0-or-later
"""Apply each stable C interface review to its pinned cohort in chronological order."""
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
    # Keep the previous verdicts stable when a later review changes the live matrix.
    prior = decisions_for("p134")
    clients = imports()
    calls = executed(clients)
    upstream, rust = anchors(data, clients)
    buf = io.StringIO()
    w = csv.writer(buf, lineterminator="\n")
    w.writerow("模块 符号 原版声明 原版实现 Rust实现 客户端动态引用 双侧实际调用客户端 实现状态 验证状态 P13.4复核范围与边界".split())
    for r in rows:
        if r.name in clients:
            state, note = prior[r.name]
            implementation = "已实现" if state == "已验证" else "部分实现"
            w.writerow([r.group, r.name, r.origin, " ".join(upstream[r.name]), rust[r.name],
                        clients[r.name], calls[r.name], implementation, state, note.split("。")[0]])
    return buf.getvalue()


SCOPE135 = "66686964c6e6eda7eb1c8bcce48de0152e43badaa37439b8178b00ded15f6667"


def decisions_for(phase):
    with Path(__file__).with_name(phase + ".tsv").open() as f:
        rows = list(csv.reader(f, delimiter="\t"))[1:]
    decisions = {name: (state, note) for name, state, note in rows}
    if len(rows) != len(decisions):
        raise ValueError(f"Duplicate symbol in {phase}")
    return decisions


def execution135():
    with (BASE / "p135-calls.csv").open() as f:
        rows = list(csv.DictReader(f))
    by_name = {r["symbol"]: r for r in rows}
    digest = hashlib.sha256("\n".join(sorted(by_name)).encode()).hexdigest()
    if len(rows) != 123 or digest != SCOPE135 or list(by_name) != sorted(by_name):
        raise ValueError("Expected the 123 P13.5 symbols in order")
    for name, entry in by_name.items():
        if not all(entry[k].strip() for k in ("c", "cxx")):
            raise ValueError(f"Missing C or C++ execution for {name}")
    return by_name


def apply135(rows):
    calls = execution135()
    decisions = decisions_for("p135")
    selected = {r.name for r in rows if r.group in {"sequences", "components", "properties"}
                and r.kind == "C 函数" and r.implementation == "部分实现"}
    if selected != calls.keys() or selected != decisions.keys():
        raise ValueError("P13.5 scope or evidence differs from the original 49 + 39 + 35")
    for i, r in enumerate(rows):
        if r.name not in selected:
            continue
        state, note = decisions[r.name]
        if r.group != calls[r.name]["module"] or not note or state not in ("已验证", "局部验证"):
            raise ValueError(f"Invalid P13.5 decision for {r.name}")
        sources = [r.evidence, "docs/p135-calls.csv", "docs/p135-public.csv", "docs/p135-review.zh-CN.md",
                   "docs/p13-interfaces.csv", "docs/p135-observations.csv",
                   "benchmarks/c-api/p135.py", "benchmarks/c-api/p135.c", f"benchmarks/c-api/p135_{r.group}.h"]
        if r.group == "properties":
            sources.append("benchmarks/c-api/p135_components.h")
        rows[i] = replace(r, implementation="已实现" if state == "已验证" else "部分实现",
                          verification=state, gap="P13.5 " + note, evidence=" ".join(sources))


def render135(rows, data):
    calls = execution135()
    upstream, rust = anchors(data, calls)
    buf = io.StringIO()
    w = csv.writer(buf, lineterminator="\n")
    w.writerow("模块 符号 原版声明 原版实现 Rust实现 C双侧用例数 C++双侧用例数 实现状态 验证状态 P13.5复核范围与边界".split())
    for r in rows:
        if r.name in calls:
            counts = [len(set(calls[r.name][k].split())) for k in ("c", "cxx")]
            w.writerow([r.group, r.name, r.origin, " ".join(upstream[r.name]), rust[r.name], *counts,
                        r.implementation, r.verification, r.gap.removeprefix("P13.5 ")])
    return buf.getvalue()


def final_calls():
    with (BASE / "p13-final-calls.csv").open() as f:
        calls = list(csv.DictReader(f))
    with (BASE / "p13-final-results.csv").open() as f:
        results = list(csv.DictReader(f))
    details = {(r["phase"], r["case"], int(r["line"])) for r in results}
    if len(details) != len(results):
        raise ValueError("Duplicate P13 observation")
    cases = {(p, k) for p, k, i in details if i == 0}
    for row in calls:
        for lang in ("c", "cxx"):
            if not row[lang] or any((row["phase"], case) not in cases for case in row[lang].split()):
                raise ValueError(f"Missing observed paired call for {row['symbol']}")
    if len(calls) != 209 or len({r["symbol"] for r in calls}) != 209:
        raise ValueError("Expected 209 unique P13.6 through P13.8 contracts")
    return {r["symbol"]: r for r in calls}


def apply_final(rows):
    calls = final_calls()
    pending = {r.name: i for i, r in enumerate(rows) if r.kind == "C 函数" and r.implementation == "部分实现"}
    if pending.keys() != calls.keys():
        raise ValueError("Final client list differs from open P13.5 contracts")
    for phase, size in (("p136", 69), ("p137", 71), ("p138", 69)):
        decisions = decisions_for(phase)
        if len(decisions) != size or decisions.keys() != {n for n, c in calls.items() if c["phase"] == phase}:
            raise ValueError(f"Wrong client set in {phase}")
        for name, (state, note) in decisions.items():
            index = pending[name]
            old = rows[index]
            expected = ("p136" if old.group in {"color", "encoding", "regions"} else
                        "p137" if old.group in {"image", "image_handle", "items", "aux_images"} else "p138")
            if phase != expected or state not in ("已验证", "局部验证") or not note or old.group != calls[name]["module"]:
                raise ValueError(f"Check {phase} decision for {name}")
            evidence = [old.evidence, "docs/p13-final-calls.csv", "docs/p13-final-results.csv",
                        "benchmarks/c-api/p13_final.py", f"benchmarks/c-api/{phase}.c", f"docs/{phase}.zh-CN.md"]
            rows[index] = replace(old, implementation="已实现" if state == "已验证" else "部分实现",
                                  verification=state, gap=f"P13.{phase[-1]} {note}", evidence=" ".join(evidence))


def render_final(rows, data):
    calls = final_calls()
    upstream, rust = anchors(data, calls)
    buf = io.StringIO()
    w = csv.writer(buf, lineterminator="\n")
    w.writerow("阶段 模块 符号 原版声明 原版实现 Rust实现 C双侧用例数 C++双侧用例数 实现状态 验证状态 复核范围与边界".split())
    for r in rows:
        if r.name in calls:
            call = calls[r.name]
            w.writerow([r.gap.split()[0], r.group, r.name, r.origin, " ".join(upstream[r.name]), rust[r.name],
                        len(call["c"].split()), len(call["cxx"].split()), r.implementation, r.verification,
                        r.gap.partition(" ")[2]])
    return buf.getvalue()


def outstanding(tables):
    """Keep per-assertion gaps separate from the stable function census."""
    buf = io.StringIO()
    w = csv.writer(buf, lineterminator="\n")
    w.writerow("表 模块 条目 上游位置 实现状态 验证状态 范围与差距 已有证据".split())
    for table in ("api", "config", "test-cases", "test-details", "cli"):
        for r in tables[table]:
            if r.verification not in ("已验证", "原版用例通过"):
                w.writerow([table, r.group, r.name, r.origin, r.implementation, r.verification, r.gap, r.evidence])
    return buf.getvalue()


def upstream_cases(rows):
    with (BASE / "p13-catch.csv").open() as f:
        records = list(csv.DictReader(f))
    pending = {(r["suite"], r["case"]) for r in records}
    if len(records) != 26 or len(pending) != 26 or any(r["original"] != "pass" or r["rust"] != "pass"
                                                       for r in records):
        raise ValueError("Recheck the 26 unmodified Catch2 cases against both providers")
    for i, r in enumerate(rows):
        key = r.group, r.name
        if key not in pending:
            continue
        pending.remove(key)
        # Keep the independent Rust port inventory. Direct execution via
        # the original binary also covers cases that have no Rust port.
        state = "已验证" if r.implementation == "已移植" else "原版用例通过"
        rows[i] = replace(r, verification=state,
                          gap="P13.10 原版测试程序在两套动态库上通过。" + (r.gap if r.implementation != "未移植" else "未另写 Rust 测试。"),
                          evidence=(r.evidence + " benchmarks/c-api/upstream_cases.py docs/p13-catch.csv").strip())
    if pending:
        raise ValueError(f"Missing upstream cases {pending}")
