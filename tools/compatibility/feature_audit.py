# SPDX-License-Identifier: LGPL-3.0-or-later
"""Assess the fixed libheif feature contracts independently of historical reviews."""

import csv
from collections import Counter
from dataclasses import replace
from hashlib import sha256
from io import StringIO
import json
from pathlib import Path
import re

from catalog import ROOT, VERSION


HERE = Path(__file__).resolve().parent
CRITERIA = HERE / "acceptance.tsv"
FINDINGS = HERE / "feature-audit.tsv"
# A deliberate change to the upstream contract needs a new edition and a migration note.
# Do not pin observations, implementation states, evidence or unresolved item counts.
EDITION = "1.23.7-1"
CONTRACT_DIGEST = "d909acbb3cea9fde392ff837160e678b81fef8a9f45caee0e8d434b7777cf616"
KEYS = ("编号", "模块", "条目", "通过条件")
REASONS = ("Rust 功能缺失", "范围内待验证", "原版问题", "第三方兼容性", "真机待验证", "精度与策略差异")
RESULTS = ("编号", "条目", "实现状态", "验证状态", "实现依据", "验证依据", "核对结果", *REASONS)
CSV_FIELDS = (
    "编号", "模块", "条目", "上游声明或范围", "通过条件", "上游位置",
    "P23 实现", "P23 验证", "P24.0 实现", "P24.0 验证", "P25.0 实现", "P25.0 验证", *RESULTS[2:],
)
IMPL = {"已实现", "部分实现", "未实现"}
CHECKS = {"已验证", "局部验证", "差异复现", "仅源码核对", "未验证"}


def read_table(path, fields):
    with path.open(newline="", encoding="utf-8") as f:
        reader = csv.DictReader(f, delimiter="\t", quoting=csv.QUOTE_NONE)
        if tuple(reader.fieldnames or ()) != fields:
            raise ValueError(f"Unexpected columns in {path.name}")
        rows = {}
        for row in reader:
            code = row["编号"]
            if None in row or any(not s or s != s.strip() or "\n" in s or "|" in s
                                  for s in row.values()):
                raise ValueError(f"Invalid fields in {path.name} at line {reader.line_num}")
            if not re.fullmatch(r"F[0-9]{3}", code) or code in rows:
                raise ValueError(f"Invalid or duplicate feature ID {code}")
            rows[code] = {key: "" if value == "-" else value for key, value in row.items()}
    return rows


def contracts(features, path=CRITERIA):
    """Freeze only the original behavior, identity, upstream anchor and pass condition."""
    features_by_key = {(r.group, r.name): r for r in features}
    criteria = read_table(path, KEYS)
    if len(features_by_key) != len(features):
        raise ValueError("Repeated feature in inventory")
    canonical = []
    by_key = {}
    for rule in criteria.values():
        key = rule["模块"], rule["条目"]
        if key in by_key or key not in features_by_key or not rule["通过条件"]:
            raise ValueError(f"Repeated or unknown feature contract {key}")
        row = features_by_key[key]
        by_key[key] = rule
        canonical.append([*rule.values(), row.detail, row.origin])
    if features_by_key.keys() != by_key.keys():
        raise ValueError("Incomplete feature contracts")
    payload = json.dumps([VERSION, sorted(canonical)], ensure_ascii=False, separators=(",", ":"))
    if sha256(payload.encode()).hexdigest() != CONTRACT_DIGEST:
        raise ValueError(f"Feature scope changed. Review the contract edition {EDITION}")
    return by_key


def check_paths(code, references, *, source):
    """Require local code for implementation and independent records or tests for checks."""
    paths = references.split()
    if len(set(paths)) != len(paths):
        raise ValueError(f"Duplicate evidence for {code}")
    for ref in paths:
        path = Path(ref)
        if path.is_absolute() or ".." in path.parts or not path.parts or ref != path.as_posix():
            raise ValueError(f"Non-portable evidence for {code}: {ref}")
        resolved = (ROOT / path).resolve()
        if not resolved.is_relative_to(ROOT) or not resolved.is_file() or not resolved.stat().st_size:
            raise ValueError(f"Missing evidence for {code}: {ref}")
        if source:
            valid = ref in {"CMakeLists.txt", "bindings/node/pre.js.in"} or (
                path.parts[0] in {"crates", "tools", "bindings", "examples", "plugins"}
                and "tests" not in path.parts and not path.stem.startswith("test_")
                and not path.stem.endswith("_test")
                and path.suffix in {".rs", ".c", ".cc", ".cpp", ".h", ".js", ".mjs", ".go", ".kt", ".swift", ".sh"}
            )
        elif path.parts[0] == "docs":
            valid = (path.suffix == ".csv" and "compatibility" not in path.parts
                     and path.name not in {"feature-audit.csv", "review.csv", "gaps.csv"})
            if valid:
                with resolved.open(newline="", encoding="utf-8") as f:
                    reader = csv.reader(f)
                    valid = bool(next(reader, None) and next(reader, None))
        else:
            valid = (
                path.parts[0] in {"crates", "benchmarks", "bindings", "tools"}
                and ("tests" in path.parts or path.stem.startswith("test_")
                     or path.stem.endswith("_test") or ref.startswith("benchmarks/c-api/")
                     or ref.startswith("bindings/node/") and path.suffix == ".js")
            )
        if not valid:
            raise ValueError(f"Wrong kind of evidence for {code}: {ref}")


def check_result(item):
    code, impl, check = item["编号"], item["实现状态"], item["验证状态"]
    if impl not in IMPL or check not in CHECKS or not item["核对结果"]:
        raise ValueError(f"Incomplete assessment for {code}")
    has_gap = bool(item["Rust 功能缺失"])
    if has_gap != (impl != "已实现"):
        raise ValueError(f"Implementation and Rust gap disagree for {code}")
    if impl != "未实现" and not item["实现依据"]:
        raise ValueError(f"Missing implementation evidence for {code}")
    if check == "差异复现" and not any(item[key] for key in REASONS if key not in {"真机待验证", "范围内待验证"}):
        raise ValueError(f"Missing explanation for reproduced difference: {code}")
    if check == "已验证" and (impl != "已实现" or item["范围内待验证"]):
        raise ValueError(f"Unfinished feature marked verified: {code}")
    if check in {"局部验证", "仅源码核对", "未验证"} and not (
        item["范围内待验证"] or item["Rust 功能缺失"]
    ):
        raise ValueError(f"Explain the open verification scope for {code}")
    if check in {"已验证", "差异复现", "局部验证"} and not item["验证依据"]:
        raise ValueError(f"Missing verification evidence for {code}")
    if set(item["实现依据"].split()) & set(item["验证依据"].split()):
        raise ValueError(f"Code cannot be its own test for {code}")
    check_paths(code, item["实现依据"], source=True)
    check_paths(code, item["验证依据"], source=False)


def records(features, findings=None, criteria=CRITERIA):
    # The comparison column always uses the archived status, never the live assessment.
    history = {}
    for line in (HERE / "features-p23.tsv").read_text(encoding="utf-8").splitlines():
        if line and not line.startswith("#"):
            group, name, _, impl, check, *_ = line.split("\t")
            if (group, name) in history:
                raise ValueError(f"Duplicate P23 feature {name}")
            history[group, name] = impl, check
    keys = contracts(features, criteria)
    if history.keys() != keys.keys():
        raise ValueError("P23 feature keys do not match the assessment edition")
    decisions = read_table(FINDINGS if findings is None else findings, RESULTS)
    if decisions.keys() != {r["编号"] for r in keys.values()}:
        raise ValueError("Assessment must cover each contract exactly once")
    # Snapshots supply comparison columns only, never the live verdict.
    baselines = {}
    for phase in ("P24", "P25"):
        with (ROOT / f"docs/{phase.lower()}/baseline.csv").open(newline="", encoding="utf-8") as f:
            archive = list(csv.DictReader(f))
        baseline = {r["编号"]: r for r in archive}
        if len(archive) != len(baseline) or decisions.keys() != baseline.keys():
            raise ValueError(f"{phase}.0 comparison must cover each contract exactly once")
        baselines[phase] = baseline
    out = []
    for row in features:
        key = row.group, row.name
        rule = keys[key]
        item = decisions[rule["编号"]]
        if item["条目"] != row.name:
            raise ValueError(f"Wrong assessment for {rule['编号']}")
        check_result(item)
        old_impl, old_check = history[key]
        previous = {}
        for phase, baseline in baselines.items():
            base = baseline[rule["编号"]]
            if base["条目"] != row.name:
                raise ValueError(f"Wrong {phase}.0 comparison for {rule['编号']}")
            for field in ("实现", "验证"):
                previous[f"{phase}.0 {field}"] = base[field + "状态"]
        out.append({**rule, "上游声明或范围": row.detail, "上游位置": row.origin,
                    "P23 实现": old_impl, "P23 验证": old_check, **previous, **item})
    return out


def project(row, result):
    """Show current proofs first and preserve earlier references for historical checks."""
    paths = result["实现依据"].split() + result["验证依据"].split() + row.evidence.split()
    notes = [result["核对结果"]] + [f"{k}　{result[k]}" for k in REASONS if result[k]]
    current = next((stage for stage in ("P25", "P24")
                    if any(p.startswith(f"docs/{stage.lower()}/") for p in result["验证依据"].split())), row.phase)
    return replace(
        row, implementation=result["实现状态"], verification=result["验证状态"],
        phase=current,
        gap=" ".join(notes), evidence=" ".join(dict.fromkeys(paths))
    )


def current(features):
    """Reject stale verdicts, findings or evidence before publishing any view."""
    rows = records(features)
    for feature, result in zip(features, rows, strict=True):
        if project(feature, result) != feature:
            raise ValueError(f"Stale feature assessment for {result['编号']}")
    return rows


def apply(features, findings=None):
    """The last step in matrix generation. No historical count is an acceptance test."""
    rows = records(features, findings)
    features[:] = [project(row, result) for row, result in zip(features, rows, strict=True)]
    return rows


def export(rows):
    out = StringIO()
    writer = csv.DictWriter(out, fieldnames=CSV_FIELDS, lineterminator="\n")
    writer.writeheader()
    writer.writerows(rows)
    return out.getvalue()


def totals(rows):
    summary = Counter()
    for row in rows:
        summary["总计"] += 1
        summary[row["实现状态"]] += 1
        summary[row["验证状态"]] += 1
        summary["原已实现"] += row["P23 实现"] == "已实现"
        summary["原已验证"] += row["P23 验证"] == "已验证"
        for reason in REASONS:
            summary[reason] += bool(row[reason])
    return summary
