# SPDX-License-Identifier: LGPL-3.0-or-later
"""Regenerate or check all published compatibility inventories."""
import argparse
import csv
import io
import json
import re
from collections import Counter
from dataclasses import astuple, replace
from pathlib import Path

from cases import inventory
from catalog import (COLUMNS, DEST, DIGEST, ROOT, UPSTREAM, VERSION,
                     feature_rows, source_files)
from configuration import build_options, cli_options, codecs, encoder_parameters, extra_codecs
from headers import bindings, headers, public_headers, verify_exports
from feature_report import audit_report
from report import report
import feature_audit
import p24_review
import p25_review
import review

HERE = Path(__file__).resolve().parent
TABLES = {
    "features": "功能行为",
    "codecs": "格式、方向与后端",
    "api": "公开 C 函数、数据与扩展声明",
    "types": "C 类型、枚举值、字段、宏和回调",
    "cpp": "C++ 类及公开成员",
    "bindings": "Go 与 JavaScript 绑定",
    "config": "构建、运行时和编码器配置",
    "cli": "命令行长短选项",
    "test-targets": "CTest 目标和构建条件",
    "test-cases": "Catch2 用例与标签",
    "test-details": "Catch2 分支与参数生成器",
    "test-bindings": "C 编译、Go 与 JavaScript 测试",
}
IMPLEMENTATION = {"已实现", "部分实现", "未实现", "已移植", "部分移植", "未移植"}
VERIFICATION = {"已验证", "局部验证", "差异复现", "仅源码核对", "未验证", "未在 Rust 运行", "上游停用", "原版用例通过"}


def assemble(data):
    tables = {key: [] for key in TABLES}
    tables["features"].extend(feature_rows(data))
    tables["codecs"].extend(codecs(data))
    tables["codecs"].extend(extra_codecs(data))
    headers(data, tables)
    tables["bindings"].extend(bindings(data))
    tables["config"].extend(build_options(data))
    tables["config"].extend(encoder_parameters(data))
    tables["cli"].extend(cli_options(data))
    inventory(data, tables)
    for name, rows in tables.items():
        if name != "features":
            rows.sort(key=lambda r: (r.group, r.origin.split("#")[0],
                                     int(r.origin.split("#L")[1]), r.kind, r.name))
    return tables


def apply_status(tables, path, *, direct=True, latest=True):
    lookup = {}
    for table, rows in tables.items():
        for i, r in enumerate(rows):
            key = (table, r.kind, r.group, r.name, r.origin)
            if key in lookup:
                raise ValueError(f"Duplicate key {key}")
            lookup[key] = i
    for line in path.read_text().splitlines():
        if not line or line.startswith("#"):
            continue
        fields = line.split("\t")
        key = tuple(fields[:5])
        if key not in lookup or key[0] == "features":
            raise ValueError(f"Unknown, repeated or curated status key {key}")
        i = lookup.pop(key)
        impl, check, gap, evidence, phase = fields[5:]
        rows = tables[key[0]]
        if (check == "上游停用") != (rows[i].verification == "上游停用"):
            raise ValueError(f"Upstream guards cannot be overridden {key}")
        rows[i] = replace(rows[i], implementation=impl, verification=check, gap=gap,
                          evidence=evidence, phase=phase)
    review.apply(tables["api"])
    review.apply135(tables["api"])
    # Preserve the P13.5 snapshot for historical Rust/C boundary checks.
    previous = tuple(tables["api"])
    review.apply_final(tables["api"])
    review.upstream_cases(tables["test-cases"])
    if direct:
        review.p14(tables)
        if latest:
            apply_current(tables)
    return previous


def apply_current(tables):
    append_history(tables)
    p24_review.apply(tables)
    p25_review.apply(tables)
    feature_audit.apply(tables["features"])


def append_history(tables):
    """Keep earlier scope notes and test associations independently reproducible."""
    review.p15(tables)
    review.p162(tables)
    review.experimental_images(tables)
    review.p20(tables)
    review.p21(tables["features"])
    review.p219(tables)
    review.p22(tables)
    review.p23(tables)


def validate(tables, data):
    # Independent checkpoints for this release. Review with every upstream bump.
    expected = {"api": 487, "types": 670, "cpp": 147, "bindings": 420, "config": 249,
                "cli": 168, "codecs": 31, "test-targets": 126, "test-cases": 548,
                "test-details": 210, "test-bindings": 9}
    if len(public_headers(data)) != 29 or not tables["features"]:
        raise ValueError("Header manifest or feature inventory is incomplete")
    for key, count in expected.items():
        if len(tables[key]) != count:
            raise ValueError(f"Check {key} against the release: expected {count}, got {len(tables[key])}")
    if Counter(r.kind for r in tables["api"]) != {"C 函数": 465, "C 数据": 1, "扩展声明": 17, "实验函数": 4}:
        raise ValueError("Review exported and experimental declarations separately")
    if sum(r.verification == "上游停用" for r in tables["test-cases"]) != 2:
        raise ValueError("Review disabled cases")
    for key, rows in tables.items():
        for r in rows:
            file, line = r.origin.rsplit("#L", 1)
            if file not in data or not 1 <= int(line) <= data[file].count("\n") + 1:
                raise ValueError(f"Bad upstream location {r.origin}")
            if not all([r.kind, r.group, r.name, r.detail, r.gap]) or \
                    r.implementation not in IMPLEMENTATION or r.verification not in VERIFICATION or \
                    not re.fullmatch(r"P(?:[1-9]|1[0-9]|2[012345])(?: → P12)?", r.phase):
                raise ValueError(f"Incomplete status in {key}: {r}")
            if r.verification in {"已验证", "局部验证", "仅源码核对", "差异复现"} or \
                    r.implementation not in {"未实现", "未移植"}:
                if not r.evidence.strip():
                    raise ValueError(f"Missing evidence for {r.name}")
            if r.verification == "已验证" and r.implementation not in {"已实现", "已移植"}:
                raise ValueError(f"Partial item marked verified: {r.name}")
            for evidence in r.evidence.split():
                path = (ROOT / evidence).resolve()
                if not path.is_relative_to(ROOT) or not path.is_file():
                    raise ValueError(f"Invalid repository evidence {evidence}")
            if any("\n" in v or "/tmp/" in v or str(ROOT) + "/" in v for v in astuple(r)):
                raise ValueError(f"Non-portable source field in {key} at {r.origin}")


def outputs(tables):
    audit = feature_audit.current(tables["features"])
    result = {
        p25_review.DIR / "config-review.csv": p25_review.export(tables["config"]),
        DEST.parent / "compatibility.zh-CN.md": report(tables, TABLES, audit),
        DEST.parent / "feature-audit.csv": feature_audit.export(audit),
        DEST.parent / "feature-audit.zh-CN.md": audit_report(audit),
    }
    for key, rows in tables.items():
        out = io.StringIO()
        writer = csv.writer(out, lineterminator="\n")
        writer.writerow(COLUMNS)
        writer.writerows(astuple(r) for r in rows)
        result[DEST / (key + ".csv")] = out.getvalue()
    return result


def render_html(tables, target):
    values = {"names": TABLES, "columns": COLUMNS, "upstream": UPSTREAM, "version": VERSION,
              "edition": feature_audit.EDITION, "reasons": feature_audit.REASONS,
              "fields": feature_audit.CSV_FIELDS,
              "assessment": feature_audit.current(tables["features"]),
              "audit": review.p23_audit(), "calls": review.direct_calls("p23"),
              "desktop": p24_review.desktop_calls(tables["api"]),
              "rows": {key: [astuple(r) for r in rows] for key, rows in tables.items()}}
    payload = json.dumps(values, ensure_ascii=False, separators=(",", ":")).replace("<", "\\u003c")
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_text((HERE / "view.html").read_text().replace("/* INVENTORY */", payload))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--archive", type=Path,
                        default=ROOT / f"target/libheif-bench/libheif-{VERSION}.tar.gz")
    parser.add_argument("--library", type=Path, help="Also compare with nm -D on the pinned reference")
    parser.add_argument("--check", action="store_true", help="Fail on stale documentation")
    parser.add_argument("--html", type=Path, help="Export an optional standalone searchable copy")
    args = parser.parse_args()
    if not args.archive.is_file():
        parser.error("Missing archive. Run benchmarks/libheif/build.sh first or use --archive")
    build = (ROOT / "benchmarks/libheif/build.sh").read_text().splitlines()
    if f"version={VERSION}" not in build or f"digest={DIGEST}" not in build:
        raise ValueError("Matrix and benchmark reference must pin the same release")
    data = source_files(args.archive)
    tables = assemble(data)
    apply_status(tables, HERE / "status.tsv", latest=False)
    # Older per-symbol reports document the decisions at their review.
    # Keep later evidence in the current inventory and the live gap list.
    reviewed = tuple(tables["api"])
    apply_current(tables)
    validate(tables, data)
    if args.library:
        verify_exports(tables["api"], args.library)
    files = outputs(tables)
    files[DEST.parent / "c-review.csv"] = review.render(reviewed, data)
    files[DEST.parent / "p135-review.csv"] = review.render135(reviewed, data)
    files[DEST.parent / "p13-final-review.csv"] = review.render_final(reviewed, data)
    files[DEST.parent / "p13-outstanding.csv"] = review.outstanding(tables)
    if args.check:
        stale = [p for p, s in files.items() if not p.is_file() or p.read_bytes() != s.encode()]
        stale.extend(set(DEST.glob("*.csv")) - files.keys())
        if stale:
            raise SystemExit("Update the matrix: " + ", ".join(str(p.relative_to(ROOT)) for p in stale))
    else:
        DEST.mkdir(parents=True, exist_ok=True)
        for path, value in files.items():
            path.write_bytes(value.encode())
    if args.html:
        render_html(tables, args.html)
    print(" / ".join(f"{key} {len(rows)}" for key, rows in tables.items()))
    counts = feature_audit.totals(feature_audit.current(tables["features"]))
    print(f"Contracts {feature_audit.EDITION} · implemented {counts['已实现']}/{counts['总计']}"
          f" · verified {counts['已验证']}/{counts['总计']} · differences {counts['差异复现']}")


if __name__ == "__main__":
    main()
