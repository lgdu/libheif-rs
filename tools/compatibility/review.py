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


def p14(tables):
    """Overlay direct executions, without inferring independent Rust ports."""
    def load(panel):
        with (BASE / f"p142-{panel}.csv").open() as stream:
            return list(csv.DictReader(stream))

    def by_location(panel, expected):
        records = load(panel)
        result = {(r["suite"], r["source"]): r for r in records}
        if len(records) != expected or len(result) != expected:
            raise ValueError(f"Duplicate or missing Catch2 locations in {panel}")
        return result

    cases = by_location("cases", 303)
    modules = by_location("conditional", 25)
    if any(key not in cases or cases[key]["case"] != row["case"] for key, row in modules.items()):
        raise ValueError("Unexpected conditional case")
    cases.update(modules)
    failures = {(r["suite"], r["source"]) for r in load("gaps")}
    if failures != {key for key, row in cases.items() if row["rust"] == "fail"}:
        raise ValueError("Upstream assertion differences have changed")
    suites = {}
    for i, r in enumerate(tables["test-cases"]):
        key = r.group, r.origin
        result = cases.pop(key, None)
        if not result:
            continue
        if (result["original"] != "pass" or result["rust"] not in {"pass", "fail"}
                or r.verification == "上游停用" or result["case"].strip() != r.name.strip()):
            raise ValueError(f"Review test conditions for {key}")
        passed = key not in failures
        evidence = "benchmarks/c-api/p142_cases.py docs/p142-cases.csv"
        if key in modules:
            evidence += " docs/p142-conditional.csv"
        if not passed:
            evidence += " docs/p142-gaps.csv"
        suites.setdefault(r.group, []).append(passed)
        state = ("已验证" if r.implementation == "已移植" else "原版用例通过") if passed else "差异复现"
        verdict = "两端通过" if passed else "原版通过，Rust 首次未通过的断言见差异表"
        scope = "含上游 heifio 前端，" if r.group in {"exif_ifd_loop", "pngdecode", "tiffdecode"} else ""
        note = "未另写 Rust 用例。" if r.implementation == "未移植" else "此前移植范围见下文。" + r.gap
        tables["test-cases"][i] = replace(
            r, verification=state, gap=f"P14.2 {scope}{verdict}。{note}",
            evidence=(r.evidence + " " + evidence).strip())
    if cases or len(suites) != 85:
        raise ValueError("Unmapped upstream programs")
    for i, r in enumerate(tables["test-targets"]):
        results = suites.pop(r.name, None)
        if results is not None:
            passed = sum(results)
            state = ("已验证" if r.implementation == "已移植" else "原版用例通过") if all(results) else "差异复现"
            tables["test-targets"][i] = replace(
                r, verification=state, gap=f"P14.2 原版程序直接对照 {passed}/{len(results)} 例两端通过。" + r.gap,
                evidence=(r.evidence + " docs/p142-cases.csv docs/p142-conditional.csv docs/p142.zh-CN.md").strip())
    if suites:
        raise ValueError("Unmapped CTest targets")

    # These translation units cannot be linked to a stable C provider.
    # An upstream-only success must not upgrade the Rust result.
    internal = by_location("scope", 243)
    private = {k[0] for k in internal}
    if len(private) != 41:
        raise ValueError("Recheck private C++ suite boundaries")
    for i, r in enumerate(tables["test-cases"]):
        item = internal.pop((r.group, r.origin), None)
        if item is None:
            continue
        if (item["original"] != "pass" or item["abi"] != "private-cpp" or not item["missing_symbol"]
                or r.implementation != item["port"] or "docs/p142-cases.csv" in r.evidence):
            raise ValueError(f"Unexpected internal test at {r.origin}")
        tables["test-cases"][i] = replace(r,
            gap=f"P14.2 原版通过，依赖非公开 C++ 符号，Rust 状态仅指独立移植。" + r.gap,
            evidence=(r.evidence + " docs/p142-scope.csv benchmarks/c-api/p142_scope.py").strip())
    for i, r in enumerate(tables["test-targets"]):
        if r.name in private:
            private.remove(r.name)
            tables["test-targets"][i] = replace(r,
                gap="P14.2 依赖原版内部 C++ 符号，不能直接链接稳定 ABI。" + r.gap,
                evidence=(r.evidence + " docs/p142-scope.csv benchmarks/c-api/p142_scope.py").strip())
    if private or internal:
        raise ValueError("Unmapped internal C++ tests")

    branches = by_location("sections", 60)
    for i, r in enumerate(tables["test-details"]):
        item = branches.pop((r.group, r.origin), None)
        if item is None:
            continue
        if r.kind not in ("DYNAMIC_SECTION", "SECTION"):
            raise ValueError(f"Branch kind changed at {r.origin}")
        state, label = {
            "pass": ("已验证" if r.implementation == "已移植" else "原版用例通过", "两端均通过"),
            "fail": ("差异复现", "Rust 分支断言失败"),
            "not-reached": ("局部验证", "Rust 未到达该分支，保留独立移植记录"),
            "partial": ("局部验证", "两端执行次数不同"),
        }[item["result"]]
        tables["test-details"][i] = replace(
            r, verification=state, gap=f"P14.2 {label}。" + r.gap,
            evidence=(r.evidence + " docs/p142-sections.csv benchmarks/c-api/p142_sections.py").strip())
    if branches:
        raise ValueError("Unmapped upstream sections")

    installs = load("modules")
    plugins = {f"WITH_{m['backend']}_PLUGIN" for m in installs if m["test"] == "module"
               and m["mode"] == "isolated+combined" and int(m["matches"]) > 0}
    if len(plugins) != 14 or sum(int(m["matches"]) for m in installs if m["test"] == "SDL") != 36:
        raise ValueError("Review optional module and viewer coverage")
    for i, r in enumerate(tables["config"]):
        if r.group == "CMakeLists.txt" and r.name in plugins:
            plugins.remove(r.name)
            tables["config"][i] = replace(
                r, implementation="部分实现", verification="局部验证",
                gap="P14.2 Linux x86-64 可选独立模块，单独加载和联合安装均核对描述符。未覆盖所有编解码组合。",
                evidence="CMakeLists.txt cmake/Plugins.cmake benchmarks/c-api/p142_modules.py docs/p142-modules.csv")
    if plugins:
        raise ValueError(f"Unknown optional switches {plugins}")
    settings = {(m["entry"], m["source"]): m for m in load("options")}
    if len(settings) != 34:
        raise ValueError("Review remaining configuration entries")
    for i, r in enumerate(tables["config"]):
        setting = settings.pop((r.name, r.origin), None)
        if not setting:
            continue
        impl, check, gap = {
            "ignored": ("未实现", "差异复现", "Linux CMake 未使用该设置。未安装依赖的上游工具只核对配置期行为。"),
            "platform-unverified": ("未实现", "未验证", "此平台的原生库和分发方式尚未验收。"),
            "module-only": ("部分实现", "差异复现", "影响可选模块安装，无法同步关闭 Cargo 内置后端。"),
            "rejected": ("未实现", "差异复现", "启用后主动报告配置错误，未生成上游目标。"),
            "same-plan": ("部分实现", "局部验证", "两端均启用 GeoTIFF 编译定义与链接。未对照输出文件。"),
            "project-relative": ("部分实现", "局部验证", "两端均读取配置，从各自项目根目录寻找依赖。本轮缺少内置 PNG 目录。"),
            "upstream-disabled": (r.implementation, "上游停用", "SVT 两端枚举均无此参数。"),
            "same-initial-limits": ("已实现", "已验证", "8 个 C 上下文核对 19 个默认字段。仅 off 和 OFF 关闭限制，环境更改只影响新上下文。"),
            "missing-ABI": ("未实现", "局部验证", "原版实验构建核对写入字段，Rust 未导出实验接口，不能写入。"),
        }[setting["result"]]
        tables["config"][i] = replace(r, implementation=impl, verification=check,
            gap=(r.gap + " " if check == "上游停用" else "") + "P14.2 " + gap, evidence=(r.evidence + " docs/p142-options.csv benchmarks/c-api/p142_options.py").strip())
    if settings:
        raise ValueError(f"Unmapped configuration observations {settings}")

    options = {"heif-view": {"-d", "--speedup", "--show-frame-duration", "--show-track-metadata", "--ignore-editlist"},
               "heif-enc": {"-S", "--fps", "--max-frames", "--repetitions"}}
    for i, r in enumerate(tables["cli"]):
        if r.name in options.get(r.group, ()):
            options[r.group].remove(r.name)
            tables["cli"][i] = replace(
                r, gap="P14.2 HEIC、AVIF 三帧和两轮播放，交叉核对 SDL 软件渲染与输出。其他组合待验。",
                evidence=r.evidence + " benchmarks/c-api/p142_sdl.cc benchmarks/c-api/p142_modules.py docs/p142-modules.csv")
    if any(options.values()):
        raise ValueError("Unexpected CLI options")
    symbols = {r["probe"]: r for r in load("experimental") if r["probe"].startswith("heif_")}
    if len(symbols) != 21:
        raise ValueError("Unexpected experimental ABI")
    for i, r in enumerate(tables["api"]):
        if r.name in symbols:
            entry = symbols.pop(r.name)
            if (entry["rust"], entry["upstream_stable"]) != ("absent", "absent"):
                raise ValueError(f"Review export status for {r.name}")
            status = "实验构建导出此函数。" if entry["upstream_experimental"] == "export" else "实验构建也未导出。"
            tables["api"][i] = replace(r, verification="局部验证",
                gap="P14.2 双方稳定构建均未导出。" + status + r.gap,
                evidence=(r.evidence + " docs/p142-experimental.csv benchmarks/c-api/p142_experimental.py").strip())
    if symbols:
        raise ValueError(f"Unmapped extension declarations {symbols}")


def p15(tables):
    """Keep upstream program passes independent of the Rust test-port count."""
    def keyed(name, n):
        with (BASE / "p15" / f"{name}.csv").open() as f:
            rows = list(csv.DictReader(f))
        keys = {(row["suite"], row["source"]): row for row in rows}
        if len(keys) != n or len(rows) != n:
            raise ValueError(f"Expected {n} distinct {name} results")
        return keys

    public = keyed("cases", 303)
    sections = keyed("sections", 60)
    executed = keyed("ports", 144)
    with (BASE / "p142-scope.csv").open() as f:
        private = {(r["suite"], r["source"]): r for r in csv.DictReader(f)}
    with (BASE / "p142-gaps.csv").open() as f:
        gaps = {(r["suite"], r["source"]): r["category"] for r in csv.DictReader(f)}
    if ({k: r["category"] for k, r in public.items() if r["prior"] == "fail"} != gaps
            or sum(r["mode"] == "modules" for r in public.values()) != 25):
        raise ValueError("P15 base or conditional programs changed")
    links = {}
    for group in ("codec", "pixels", "boxes"):
        filename = f"p155-{group}.csv"
        with (BASE / filename).open() as f:
            for item in csv.DictReader(f):
                key = item["suite"], item["source"]
                row = executed.pop(key)
                if (row["result"] != "pass" or row["path"] != item["test_path"]
                        or row["test"].split("::")[-1] != item["evidence"].split("::")[-1]
                        or private[key]["case"] != item["case"]):
                    raise ValueError(f"Unverified Rust port at {key}")
                links[key] = f"docs/{filename} docs/p15/ports.csv {row['path']}"
    if executed or sum(v["port"] != "已移植" and k in links for k, v in private.items()) != 143:
        raise ValueError("Missing Rust port")
    targets = {}
    for i, r in enumerate(tables["test-cases"]):
        key = r.group, r.origin
        if key in public:
            row = public.pop(key)
            if (row["case"].strip() != r.name.strip() or row["original"] != "pass" or row["rust"] != "pass"
                    or (row["prior"] == "fail") != (r.verification == "差异复现")):
                raise ValueError(f"Verify program at {key}")
            targets.setdefault(r.group, []).append("public")
            mode = "加载原版插件后" if row["mode"] == "modules" else ""
            tables["test-cases"][i] = replace(
                r, verification="已验证" if r.implementation == "已移植" else "原版用例通过",
                gap=f"P15 {mode}同一测试程序在两端通过。独立 Rust 移植另计。",
                evidence=(r.evidence + " docs/p15/cases.csv benchmarks/c-api/p15_compare.py").strip())
        elif key in private:
            prior = private.pop(key)
            targets.setdefault(r.group, []).append("private")
            if key in links:
                tables["test-cases"][i] = replace(
                    r, implementation="已移植", verification="已验证",
                    gap="P15.5 原版内部程序通过，Rust 独立核对对应行为。分支与参数组合另计。",
                    evidence=(r.evidence + " " + links[key]).strip())
            elif prior["port"] != "已移植":
                raise ValueError(f"Unhandled private case {key}")
    if private or public or len(targets) != 126:
        raise ValueError("Unexpected test program inventory")
    for i, r in enumerate(tables["test-targets"]):
        records = targets.pop(r.name, None)
        if not records:
            continue
        direct = records[0] == "public"
        if len(set(records)) != 1:
            raise ValueError(f"Ambiguous test target {r.name}")
        implementation = r.implementation if direct else "已移植"
        tables["test-targets"][i] = replace(
            r, implementation=implementation,
            verification="已验证" if implementation == "已移植" else "原版用例通过",
            gap=(f"P15 原版程序直接对照 {len(records)} 例，两端均通过。" if direct else
                 f"P15 对照 {len(records)} 项独立移植。原测试依赖非公开 C++ 接口。"),
            evidence=(r.evidence + (" docs/p15/cases.csv" if direct else " docs/p15/ports.csv")).strip())
    for i, r in enumerate(tables["test-details"]):
        row = sections.pop((r.group, r.origin), None)
        if row is None:
            continue
        if row["result"] != "pass" or int(row["rust_fail"]) or row["rust_runs"] != row["original_runs"]:
            raise ValueError(f"Branch not verified at {r.origin}")
        tables["test-details"][i] = replace(
            r, verification="已验证" if r.implementation == "已移植" else "原版用例通过",
            gap=f"P15 两端各执行 {row['rust_runs']} 次，断言均通过。",
            evidence=(r.evidence + " docs/p15/sections.csv").strip())
    if sections or targets:
        raise ValueError("Unmatched targets or branches")
    with (BASE / "p15/options.csv").open() as f:
        options = {(o["entry"], o["source"]): o for o in csv.DictReader(f)}
    if len(options) != 19:
        raise ValueError("Review P15 options")
    for i, r in enumerate(tables["config"]):
        option = options.pop((r.name, r.origin), None)
        if option:
            tables["config"][i] = replace(
                r, implementation=option["implementation"], verification=option["verification"],
                gap="P15.6 " + option["scope"], evidence=(r.evidence + " docs/p15/options.csv " + option["evidence"]).strip())
    if options:
        raise ValueError("Unmatched settings")


def p162(tables):
    """Lift only active public cases with an independently run Rust test."""
    def read(name):
        with (BASE / "p16" / f"{name}.csv").open() as f:
            rows = list(csv.DictReader(f))
        if not all(r["original"] == r["rust"] == "pass" for r in rows):
            raise ValueError(f"Review P16.2 results for {name}")
        return rows

    ports = read("ports")
    programs = {(r["suite"], r["source"]): r for r in ports}
    directory = Path("benchmarks/c-api/p162")
    functions = {f"{p.stem}::{name}" for p in (ROOT / directory).glob("*.rs")
                 for name in re.findall(r"#\[test\]\s*fn (\w+)\(\)", p.read_text())}
    if len(ports) != 142 or len(programs) != 142 or len(functions) != 142:
        raise ValueError("Review P16.2 test count")
    encoders = read("mixed-encoders")
    mixed = programs["sequence_mixed_frame_size", "tests/sequence_mixed_frame_size.cc#L70"]
    if (len(encoders) != 8 or {r["test"] for r in encoders} != {mixed["test"]}
            or {r["encoder"] for r in encoders} != {"x264", "x265", "kvazaar", "uvg266", "vvenc", "aom", "rav1e", "svt"}):
        raise ValueError("Review P16.2 mixed-size encoder registry")

    targets = {}
    evidence = " docs/p16/ports.csv benchmarks/c-api/p162/ports.py"
    for i, r in enumerate(tables["test-cases"]):
        if r.verification != "原版用例通过":
            continue
        key = r.group, r.origin
        port = programs.pop(key)
        test = port["test"]
        unit, name = test.split("::")
        line = r.origin.split("#L")[-1]
        api = {"pngdecode": "heifio", "tiffdecode": "heifio", "exif_ifd_loop": "heifio",
               "cxx_wrapper": "C++"}.get(r.group, "C")
        mode = "modules" if r.group == "derived_images_shared_input_threads" else "default"
        if ("docs/p15/cases.csv" not in r.evidence or r.implementation not in {"未移植", "部分移植"}
                or port["case"].strip() != r.name.strip() or port["api"] != api or port["mode"] != mode
                or not name.startswith(f"{r.group}_{line}_") or port["path"] != str(directory / f"{unit}.rs")
                or test not in functions):
            raise ValueError(f"Review independent Rust test for {r.origin}")
        functions.remove(test)
        targets[r.group] = targets.get(r.group, 0) + 1
        scope = {"C": "调用 C 接口", "C++": "通过上游 C++ 包装器复制 NCLX",
                 "heifio": "调用上游 heifio 验证导入结果"}[api]
        if r.group == "exif_ifd_loop":
            scope = "只验证上游 heifio 的 Exif 工具函数"
        extra = ""
        if mode == "modules":
            scope += "，加载原版 JPEG 2000 模块"
        if port == mixed:
            scope += "，另按 8 个编码器分别复核"
            extra = " docs/p16/mixed-encoders.csv"
        tables["test-cases"][i] = replace(
            r, implementation="已移植", verification="已验证",
            gap=f"P16.2 独立 Rust 用例{scope}，两端通过。分支另计。",
            evidence=r.evidence + evidence + " " + port["path"] + extra)
    if functions or programs or len(targets) != 40:
        raise ValueError("Review P16.2 public port coverage")
    for i, r in enumerate(tables["test-targets"]):
        if r.name not in targets:
            continue
        count = targets.pop(r.name)
        if r.verification != "原版用例通过" or "docs/p15/cases.csv" not in r.evidence:
            raise ValueError(f"Review prior status for {r.name}")
        tables["test-targets"][i] = replace(
            r, implementation="已移植", verification="已验证",
            gap=r.gap + f" P16.2 补齐 {count} 个独立 Rust 用例。仅统计活跃用例。",
            evidence=r.evidence + evidence)
    if targets:
        raise ValueError(f"Unmatched public test targets {targets}")

    # A passing parent alone cannot upgrade a SECTION or GENERATE row.
    # Link only the values observed after the corresponding assertions.
    by_source = {r["source"]: r for r in ports}
    details = read("port-details")
    branches = {(r["suite"], r["source"]): r for r in details}
    if len(branches) != 28 or len(details) != 28:
        raise ValueError("Review P16.2 branch inventory")
    for i, r in enumerate(tables["test-details"]):
        row = branches.pop((r.group, r.origin), None)
        if row is None:
            continue
        case = by_source[row["case_source"]]
        if (row["kind"] != r.kind or row["test"] != case["test"] or case["suite"] != r.group
                or not r.detail.startswith(case["case"].strip() + " / ")
                or r.implementation == "已移植" or r.verification == "上游停用"):
            raise ValueError(f"Unexpected parent for branch {r.origin}")
        values = row["values"].split("|")
        expected = {"derived_images_shared_input_threads": 3, "mini_security_limits": 4,
                    "mini_decode": 2, "overlay_amplification": 2, "sequence_mixed_bit_depth": 2}
        if len(set(values)) != len(values) or not all(values) or len(values) != expected.get(r.group, 1):
            raise ValueError(f"Review branch values for {r.origin}")
        tables["test-details"][i] = replace(
            r, implementation="已移植", verification="已验证",
            gap=f"P16.2 独立 Rust 用例记录断言结果，两端各通过 {len(values)} 组。",
            evidence=(r.evidence + " docs/p16/port-details.csv benchmarks/c-api/p162/ports.py " + case["path"]).strip())
    if branches:
        raise ValueError(f"Unmatched P16.2 branches {branches}")
    p173(tables, by_source, details)
    p181(tables)


def p173(tables, p16_cases, p16_details):
    """Check assertion output separately from the active TEST_CASE inventory."""
    def read(name, count):
        with (BASE / f"{name}.csv").open() as stream:
            rows = list(csv.DictReader(stream))
        indexed = {row["source"]: row for row in rows}
        if len(rows) != len(indexed) or len(indexed) != count:
            raise ValueError(f"Review {name} inventory")
        return indexed

    public = read("p17/ports", 142)
    digests = read("p17/ports-io", 19)
    readers = {"pngdecode": "Rust+C", "tiffdecode": "Rust+C", "exif_ifd_loop": "Rust"}
    evidence = " docs/p17/ports-io.csv benchmarks/c-api/p162/import.rs"
    for i, r in enumerate(tables["test-cases"]):
        if r.origin not in p16_cases:
            continue
        previous = p16_cases[r.origin]
        current = public.pop(r.origin)
        if current != dict(previous, api=readers.get(r.group, previous["api"])):
            raise ValueError(f"Review P17.3 public client results at {r.origin}")
        gap = r.gap
        extra = " docs/p17/ports.csv"
        if r.group in readers:
            digest = digests.pop(r.origin)
            if (previous["api"] != "heifio" or digest["suite"] != r.group
                    or digest["test"] != current["test"] or int(digest["bytes"]) <= 0
                    or not re.fullmatch(r"[a-f0-9]{64}", digest["sha256"])):
                raise ValueError(f"Review independent fixture import at {r.origin}")
            extra += evidence
            gap = ("P17.3 测试用 Rust Exif 辅助函数与上游 heifio 的查询、编辑结果一致。未调用解码器。"
                   if r.group == "exif_ifd_loop" else
                   "P17.3 测试用 Rust 导入器写入两端 C 图像，有效像素与 heifio 对照结果一致。")
        tables["test-cases"][i] = replace(r, gap=gap, evidence=r.evidence + extra)
    if public or digests:
        raise ValueError("Unmatched P17.3 public test results")
    for i, r in enumerate(tables["test-targets"]):
        if r.name in readers:
            tables["test-targets"][i] = replace(
                r, gap=r.gap + " P17.3 默认独立读取固定测试数据，heifio 仅作对照。",
                evidence=r.evidence + evidence)

    with (BASE / "p15/ports.csv").open() as stream:
        private = {row["source"]: row for row in csv.DictReader(stream)}
    prior = {row["source"]: row for row in p16_details}
    mapping = read("p17/ports-details", 210)
    cases = {r.origin: r for r in tables["test-cases"]}
    for i, r in enumerate(tables["test-details"]):
        row = mapping.pop(r.origin)
        parent = cases[row["case_source"]]
        if (row["kind"] != r.kind or r.group != row["suite"] or parent.group != r.group
                or parent.verification != "已验证" or not r.detail.startswith(parent.name + " / ")):
            raise ValueError(f"Review P17.3 branch parent for {r.origin}")
        scope = row["scope"]
        extra = "docs/p17/ports-details.csv benchmarks/c-api/p173/details.py"
        if r.verification == "已验证":
            if old := prior.pop(r.origin, None):
                if (scope != "dual-port" or row["evidence"] != "docs/p16/port-details.csv"
                        or any(row[k] != old[k] for k in ("test", "case_source", "values"))):
                    raise ValueError(f"Review P16.2 dual replay at {r.origin}")
            elif (scope != "prior" or not row["evidence"] or row["evidence"] not in r.evidence
                  or row["test"] or row["values"]):
                raise ValueError(f"Review prior assertion evidence at {r.origin}")
            tables["test-details"][i] = replace(r, evidence=r.evidence + " " + extra)
            continue
        port = private[parent.origin]
        values = row["values"].split("|")
        test, path = port["test"], port["path"]
        if r.origin == "tests/conversion.cc#L1838":
            companion = private["tests/conversion.cc#L1042"]
            test += "|" + companion["test"]
            path += " " + companion["path"]
            if values[-4:] != ["RGB-8-8-16", "RGB-8-8-8", "signed-8", "signed-16"]:
                raise ValueError("Missing mixed depth or bypass assertions")
        if (r.verification != "未在 Rust 运行" or row["test"] != test
                or row["evidence"] != path or not all(values)):
            raise ValueError(f"Review P17.3 assertion record for {r.origin}")
        expected = "rust"
        gap = f"P17.3 独立 Rust 测试通过，记录 {len(values)} 次分支断言结果。"
        if r.group == "conversion" and r.origin.split("#L")[1] in ("526", "528"):
            expected = "matrix-subset"
            gap = "P17.3 已验证七组采样偏好下的代表性转换，未遍历全部颜色状态组合。"
        if r.origin == "tests/conversion.cc#L1838":
            gap = "P17.3 通过实际解码适配层核对混合位深转 SDR 和统一 8 位输入跳过降位。"
        if r.origin in ("tests/conversion.cc#L576", "tests/conversion.cc#L578"):
            if values != ["1728"] * 7:
                raise ValueError("Review unsupported conversion state counts")
            gap = "P17.3 去除上游跳过的状态对后，七组偏好各验证 1,728 次拒绝。"
        if scope != expected:
            raise ValueError(f"Review P17.3 branch scope at {r.origin}")
        tables["test-details"][i] = replace(
            r, phase="P17", gap=gap, evidence=f"{extra} docs/p15/ports.csv {path}",
            implementation="已移植" if scope == "rust" else "部分移植",
            verification="已验证" if scope == "rust" else "局部验证")
    if prior or mapping:
        raise ValueError("Unmatched P17.3 branch records")


def p181(tables):
    """Only close the two generation axes after the paired conversion replay."""
    with (BASE / "p18/color.csv").open() as stream:
        rows = list(csv.DictReader(stream))
    prefs = [(int(r["strict"]), int(r["down"]), int(r["up"])) for r in rows]
    if prefs != [(0, 1, 1)] + [(1, d, u) for d in range(1, 4) for u in (1, 2)]:
        raise ValueError("Review P18.1 filter preferences")
    for r in rows:
        total = int(r["rust"]) + sum(int(r[k]) for k in ("MonochromeTarget", "Upsampling", "Downsampling"))
        if (total != 74 * 74 or total != int(r["pairs"]) or int(r["alpha_delta"])
                or int(r["rust"]) != int(r["original"]) + int(r["mono_alpha"]) + int(r["sampled_alpha"])
                or not 0 < int(r["roundtrips"]) <= int(r["rust"])
                or not 0 < int(r["exact"]) <= int(r["original"])
                or int(r["max8"]) > 2 or int(r["max12"]) > 21
                or not re.fullmatch("[0-9a-f]{64}", r["sha256"])):
            raise ValueError("Review P18.1 color results")
    if [sum(int(r[k]) for r in rows) for k in ("original", "rust", "exact", "roundtrips")] != [
            25976, 26132, 20839, 20972]:
        raise ValueError("Review P18.1 conversion coverage")
    for suffix, accepted, added, keep in [("", 25976, 156, 124), ("-sharp", 27488, 132, 136)]:
        with (BASE / f"p19/color{suffix}.csv").open() as f:
            states = list(csv.DictReader(f))
        with (BASE / f"p19/patterns{suffix}.csv").open() as f:
            probes = list(csv.DictReader(f))
        if [(int(r["strict"]), int(r["down"]), int(r["up"])) for r in states] != prefs:
            raise ValueError("Review P19.1 filter inventory")
        if sum(int(r["original"]) for r in states) != accepted or sum(int(r["rust"]) for r in states) != accepted + added:
            raise ValueError("Review P19.1 route coverage")
        for r in states:
            rejected = sum(int(r[k]) for k in ("MonochromeTarget", "Upsampling", "Downsampling"))
            if (int(r["pairs"]) != 74 * 74 or int(r["rust"]) + rejected != int(r["pairs"])
                    or int(r["original"]) + int(r["mono_alpha"]) + int(r["sampled_alpha"]) != int(r["rust"])
                    or r["exact"] != r["original"] or any(int(r[k]) for k in ("alpha_delta", "max8", "max12"))):
                raise ValueError("Review P19.1 constant inputs")
        for pattern in ("gradient", "line"):
            series = [r for r in probes if r["pattern"] == pattern]
            if (len(series) != 14 or sum(int(r["pairs"]) for r in series) != accepted
                    or sum(int(r["preserved"]) for r in series) != keep
                    or any(r["exact"] != r["pairs"] or int(r["different"]) or int(r["max_delta"])
                           or int(r["alpha_delta"]) for r in series)):
                raise ValueError("Review P19.1 patterned inputs")
    pending = {f"tests/conversion.cc#L{line}" for line in (526, 528)}
    for i, r in enumerate(tables["test-details"]):
        if r.origin not in pending:
            continue
        if r.kind != "GENERATE" or r.phase != "P17" or r.verification != "局部验证":
            raise ValueError(f"Review P17.3 color subset at {r.origin}")
        pending.remove(r.origin)
        tables["test-details"][i] = replace(
            r, phase="P19", implementation="已移植", verification="已验证",
            gap="P19.1 两个生成器共同验证 74 × 74 × 7 组。SharpYUV 关闭和开启时，原版成功的 "
                "25,976 和 27,488 组在分步舍入的兼容模式逐码值相同。ARM64 默认优化的 12 位渐变最大差 1。默认仅补 Alpha 时保留颜色。",
            evidence=r.evidence + " docs/p181-color.zh-CN.md docs/p18/color.csv docs/p191-color.zh-CN.md "
                     "docs/p19/color.csv docs/p19/color-sharp.csv docs/p19/patterns.csv docs/p19/patterns-sharp.csv "
                     "docs/p19/patterns-native-arm.csv docs/p19/patterns-native-arm-sharp.csv "
                     "benchmarks/c-api/p191_patterns.py crates/heif-pixels/src/convert/route.rs "
                     "benchmarks/c-api/p181_color.py benchmarks/c-api/p181_color.inc "
                     "crates/heif-pixels/src/convert.rs crates/heif-pixels/tests/color_state.rs")
    if pending:
        raise ValueError("Missing P19.1 conversion generators")


def experimental_images(tables):
    """Track optional image functions separately from the stable ABI inventory."""
    for table, count in (("api", 4), ("types", 6), ("config", 11)):
        found = 0
        for i, r in enumerate(tables[table]):
            if not (r.kind == "实验函数" or r.group == "heif_tiled_image_parameters" or
                    (r.group == "experimental" and r.name.startswith(("heif_pyramid_layer_info", "heif_tiled_image_parameters")))):
                continue
            found += 1
            note = ("二维同配置 AV1 或 HEVC。已测可见尾块与独立透明图块，额外维度仅允许为零。"
                    if "tiled" in r.name or "tiled" in r.group else
                    "一份文件两组各三层，独立图层双向验证，Grid 层仅 Rust 写出并由双方读取。")
            tables[table][i] = replace(
                r, implementation="部分实现", verification="局部验证", phase="P17",
                gap="P17.2 WITH_EXPERIMENTAL_IMAGE_API 单独启用。默认 466 个稳定符号保持不变。" + note,
                evidence="docs/p162-layers.zh-CN.md benchmarks/c-api/p162_layers.cc docs/p16/layers.csv docs/p16/layers-stable.csv docs/p17/images.csv docs/p172-images.zh-CN.md")
        if found != count:
            raise ValueError(f"Review experimental {table} coverage")
    for i, r in enumerate(tables["config"]):
        if r.name == "ENABLE_EXPERIMENTAL_FEATURES":
            tables["config"][i] = replace(r, phase="P16",
                gap="控制 heif-enc 实验元数据选项。四个实验函数和头文件由 WITH_EXPERIMENTAL_IMAGE_API 单独启用。",
                evidence=r.evidence + " CMakeLists.txt docs/p162-layers.zh-CN.md")


def p20_decode_results():
    """Keep the RGB8 workloads and the two C library combinations distinct."""
    def read(name):
        with (BASE / "p20/perf" / (name + ".csv")).open(encoding="utf-8") as source:
            return list(csv.DictReader(source))

    def bounds(rows, key, digits=2, unit=""):
        values = [float(r[key]) for r in rows]
        return "–".join(f"{f(values):.{digits}f}{unit}" for f in (min, max))

    def totals(rows, count):
        if not rows or sum(int(r.get("samples", "1")) for r in rows) != count:
            raise ValueError("Incomplete P20 performance panel")
        times = sum(int(r["self_ok"]) for r in rows)
        peaks = sum(int(r["memory_ok"]) for r in rows)
        return f"库自身 {times}/{count}、峰值 {peaks}/{count} 达标。"

    heic = read("heic-decode")
    native = [r for r in heic if r["worker"] == "same_codec"]
    hdr = read("hdr-decode")
    results = {
        "apple": totals(read("apple-hdr"), 30),
        "hdr": (f"主测试{totals(hdr, 102)}库自身加速 {bounds(hdr, 'self_speedup')} 倍，"
                f"整进程峰值 RSS 下降 {bounds(hdr, 'saved_percent', 1, '%')}。"
                f"含合成的整图速度为原版的 {bounds(hdr, 'overall_speedup')} 倍。"
                "固定码流交换网格解码预算的交叉复测" + totals(read("hdr-grid-cross"), 18)),
    }
    for codec, rows, expected in (("HEIC", [r for r in heic if r["worker"] == "rust"], 54),
                                  ("AVIF", read("decode"), 24)):
        text = (f"Rust 接口{totals(rows, expected)}库自身加速 {bounds(rows, 'self_speedup')} 倍，"
                f"整进程峰值 RSS 下降 {bounds(rows, 'saved_percent', 1, '%')}。"
                f"整图速度为原版的 {bounds(rows, 'overall_speedup')} 倍，仅作记录。")
        if codec == "HEIC":
            text += "同用 libde265 1.1.3 的对照组" + totals(native, 54)
        for panel, description, count in (
            ("sdk-c11-images", "主图 C11 默认 SDK", 36 if codec == "HEIC" else 16),
            ("sdk-images", "主图 C++ 默认 SDK", 36 if codec == "HEIC" else 16),
            ("sdk-c11", "小图 C11 默认 SDK", 16),
            ("sdk", "小图 C++ 默认 SDK", 16),
            ("c", "小图 C++ 同解码器", 16),
        ):
            subset = [r for r in read(panel + "-decode") if r["codec"] == codec]
            text += description + "，" + totals(subset, count)
        results[codec] = text
    return results


def p20(tables):
    """Keep older snapshots intact while tying live rows to P20 evidence."""
    results = p20_decode_results()
    sharp = ("crates/heif-pixels/src/convert/sharp.rs crates/heif-pixels/tests/sharp.rs "
             "crates/native/rgb_encode.rs benchmarks/c-api/p201_sharp.sh "
             "docs/p20/c-filters-sharp.csv docs/p20/c-encode-sharp.csv docs/p20/c-encode-public-sharp.csv "
             "docs/p20/hosted/c-encode-sharp.csv docs/p20/hosted/c-encode-public-sharp.csv")
    edges = ("benchmarks/c-api/p201_color.py benchmarks/c-api/p201_color.inc "
             "crates/heif-pixels/tests/color_state/edges.rs docs/p20/edges.csv docs/p20/edges-sharp.csv "
             "docs/p20/edges-native-aarch64.csv docs/p20/edges-sharp-native-aarch64.csv")
    linkage = ("crates/heif-capi/Cargo.toml cmake/ProviderPackage.cmake cmake/libheif-config.cmake.in "
               "cmake/libheif.pc.in benchmarks/c-api/p201_linkage.py benchmarks/c-api/p201_linkage.cc "
               "benchmarks/c-api/test_p201_linkage.py "
               "examples/cmake/CMakeLists.txt examples/cmake/compare.cmake tools/release/check-linux.sh "
               "tools/release/linux-sdk.sh tools/release/native-sdk.sh .github/workflows/p15-native.yml "
               "tools/release/x265-runtime.c tools/release/x265-runtime.sh tools/release/check-encoders.sh "
               "tools/release/aom-runtime.c tools/release/aom-runtime.sh "
               "tools/release/still.ld "
               "benchmarks/c-api/p20_encoders.c crates/heif-capi/src/encoder.rs crates/heif-heic/src/x265.c "
               "docs/p13-packaging.zh-CN.md docs/p20/offline.csv benchmarks/c-api/p204_sdk.sh "
               "benchmarks/c-api/p204_snapshot.py docs/p20/distribution/offline.csv "
               "docs/p20/distribution/default-sdk.csv docs/p20/distribution/native.csv "
               "benchmarks/c-api/rs_decoder_compare.py benchmarks/c-api/extended.py benchmarks/c-api/test_release.py "
               "docs/p20/distribution/linkage.csv docs/p20/distribution/c-heic-wide.csv "
               "docs/p20/distribution/c-static-sequences.csv docs/p20/distribution/abi.csv "
               "docs/p20/distribution/linux.csv docs/p20/regression.csv docs/p20/native.csv")
    layers = ("crates/heif-core/src/item/iso.rs crates/heif-core/src/item/derived.rs "
              "crates/native/grid/derived.rs crates/native/grid_builder/layer.rs "
              "crates/native/grid_builder.rs crates/native/grid_encode/planar.rs "
              "crates/native/gain_encode/layers.rs benchmarks/c-api/p20_layers.py docs/p20/layers.csv")
    wide = ("crates/heif-core/src/pair/gain.rs crates/native/hdr/rgb10.rs crates/native/hdr/applied.rs "
            "crates/native/gain_encode.rs crates/native/gain_encode/wide.rs crates/native/gain_encode/tiled.rs "
            "crates/heif-pixels/src/encode.rs crates/heif-avif/tests/gain.rs "
            "benchmarks/c-api/p20_rgb10.py benchmarks/c-api/p20_rgb10.c docs/p20/rgb10.csv")
    hdr_perf = ("benchmarks/avif-gain/p20_hdr.sh benchmarks/avif-gain/p20_hdr.py "
                "benchmarks/avif-gain/layers-self.cc benchmarks/avif-gain/layers_self.rs "
                "benchmarks/avif-gain/p20_hdr_controls.csv benchmarks/avif-gain/p20_hdr_report.py "
                "benchmarks/avif-gain/test_p20_hdr.py benchmarks/heic-public/p20_goals.py "
                "benchmarks/heic-public/view_p20.py docs/p204-hdr.zh-CN.md "
                "docs/p20/perf/hdr-builds.csv docs/p20/perf/hdr-decode.csv "
                "docs/p20/perf/hdr-grid-cross.csv docs/p20/perf/hdr-trials.csv")
    web = ("crates/heif-webcodecs/webcodecs.mjs crates/heif-webcodecs/webcodecs.test.mjs "
           "crates/heif-webcodecs/src/software/movie.rs crates/heif-webcodecs/src/software/edits.rs "
           "benchmarks/sequence/web_monochrome.py benchmarks/sequence/web_passes.py "
           "benchmarks/sequence/web_intervals.py docs/p20/web-passes.csv "
           "docs/p20/web-monochrome.csv docs/p20/web-linear.csv")
    client = (" benchmarks/c-api/p20_dynamic.py benchmarks/c-api/p20_dynamic_build.py "
              "benchmarks/heic-public/p20_residency.py benchmarks/heic-public/p20-view.html "
              "benchmarks/heic-public/test_p20_view.py "
              "benchmarks/c-api/p20_dynamic_report.py benchmarks/c-api/test_p20_dynamic.py "
              "benchmarks/c-api/p20_sdk_images.py benchmarks/c-api/release_rgb.py "
              "crates/native/grid/strict.rs crates/native/item_planes_tests.rs crates/native/transform.rs "
              "crates/native/grid/rotate.rs crates/heif-capi/src/limits.rs crates/heif-capi/src/metadata/items.rs "
              "crates/heif-capi/src/image.rs tools/release/check-linux.sh .github/workflows/release-sdk.yml "
              "docs/p20/c-rgb8.csv docs/p20/perf/c-builds.csv docs/p20/perf/c-decode.csv "
              "docs/p20/perf/c-trials.csv docs/p20/perf/c-stages.csv")
    client += " benchmarks/heic-public/reference_rgb.c benchmarks/heic-public/reference.cc"
    client += "".join(f" docs/p20/perf/{name}-{part}.csv"
                      for name in ("sdk", "sdk-images", "sdk-c11", "sdk-c11-images")
                      for part in ("builds", "decode", "trials", "full-trials", "stages"))
    profiles = {"preferred_chroma_downsampling_algorithm", "only_use_preferred_chroma_algorithm"}
    for table in ("config", "features", "api", "test-details"):
        for i, row in enumerate(tables[table]):
            gap = row.gap
            phase = "P20"
            if table == "config" and row.name == "BUILD_SHARED_LIBS":
                gap = ("默认同时安装动态库和静态库。BUILD_STATIC_LIBS 可独立关闭。C 和 C++ 客户端分别经 "
                       "pkg-config 与 CMake 链接。Linux 双架构、macOS ARM64、Windows GNU x86-64 均验证两种库。"
                       "Linux 双架构各以两种库核对 357 份公开样本、87 组高位深输出、119 帧动画及 8 组静态客户端写入的序列。"
                       "单独构建静态库时关闭工具及动态插件。Linux SDK 的动态库按需加载指定 ABI 的 x265 和 libaom，"
                       "缺少匹配编码器时仍可解码。静态归档直接引用编码器，须链接相应依赖。")
                evidence = linkage
            elif table == "config" and row.name in ("WITH_LIBSHARPYUV", "WITH_LIBSHARPYUV_INTERNAL"):
                gap = ("WITH_LIBSHARPYUV 默认开启，使用 sharpyuv-rs。SYSTEM 模式用系统 C 库，"
                       "INTERNAL 使用已有 C 静态库，未在源树内构建 libwebp。")
                evidence = "cmake/ProviderOptions.cmake " + sharp
            elif table == "config" and row.group == "heif_color_conversion_options" and row.name in profiles:
                gap = ("平均、最近邻和 SharpYUV 选择与强制标记分别传递。4:2:0 的 36 组强制 SharpYUV 输出一致。"
                       "4:2:2 的 32 组不可用组合与原版同时拒绝。仍需逐项覆盖其他后端。")
                evidence = sharp
            elif table == "config" and row.name == "color_conversion_options":
                gap = gap.replace("缺 SharpYUV，非严格回退平均", "支持 SharpYUV 输出 420，关闭时非严格回退平均")
                gap += " P20 静图编码及解码支持显式 SharpYUV，内嵌默认值仍为平均下采样。"
                evidence = sharp
            elif table == "api" and row.name == "heif_color_conversion_options_set_defaults":
                gap = ("独立初始化随 SharpYUV 构建状态选择严格 SharpYUV 或平均采样。内嵌默认值单独核对。")
                evidence = sharp + " benchmarks/c-api/encode.h crates/heif-capi/src/options.rs"
            elif table == "features" and row.name == "HEIC 解码":
                gap += (" P20 不透明 8 位 4:2:0 独立主图支持在 RGB 输出内暂存旋转条带和部分奇数裁剪。"
                        "先校验原始颜色信号，再应用容器颜色声明。"
                        "十份静图在三台机器共 54 组，默认使用 libde265-rs v0.1.2。" + results["HEIC"])
                evidence = ("crates/native/grid/still.rs crates/native/grid/stage.rs crates/native/grid/strict.rs "
                            "crates/native/item_planes.rs crates/native/item_planes_tests.rs "
                            "crates/heif-capi/src/decode/output.rs tools/release/still.ld "
                            "benchmarks/heic-public/heic_meter.c benchmarks/heic-public/heic_meter.py "
                            "benchmarks/heic-public/p20_heic.py benchmarks/heic-public/p20_heic_report.py "
                            "benchmarks/heic-public/test_p20_heic.py docs/p204-heic.zh-CN.md "
                            "docs/p20/perf/heic-decode.csv docs/p20/perf/heic-trials.csv "
                            "docs/p20/perf/heic-self-trials.csv docs/p20/perf/heic-builds.csv") + client
            elif table == "features" and row.name == "AVIF 解码":
                gap = gap.replace("。。", "。")
                gap += " P20 固定 dav1d 1.0.0，四份不透明静图单、双 CPU 在三台机器共 24 组。" + results["AVIF"]
                evidence = ("crates/heif-pixels/src/color.rs benchmarks/heic-public/avif_meter.c "
                            "benchmarks/heic-public/p204_avif.py benchmarks/heic-public/p204_report.py "
                            "docs/p204-perf.zh-CN.md docs/p20/perf/decode.csv docs/p20/perf/trials.csv "
                            "docs/p20/perf/self-trials.csv") + client
            elif table == "features" and row.name == "AVIF ISO 增益图封装":
                gap = gap.replace("缺逐块追加及分块增益图编码。", "")
                gap = gap.replace("支持 Y8、RGB8、10 位 PQ", "支持 Y8、RGB8、RGB10、10 位 PQ")
                gap += (" P20 HEIC 和 AVIF 各 8 份核对 altr、两套 ICC 与 clli、mdcv 关联及两个输入的 RGBA10。"
                        "严格 libavif 按顺序选择基图或连同增益图解码。另验 6 张灰阶卡的优先顺序、"
                        "底图和增益像素及 0、1、2 档线性输出。手机自动显示亮度未验证。"
                        "decode_preferred_iso_rgba 在一次解析后返回原传递函数的底图或线性 RGBA16 备用图。"
                        "GridLayer 支持分块写入。encode_iso_gain_map_rgb10 对增益使用无损 4:4:4 恒等矩阵。")
                evidence = ("crates/heif-core/src/pair/presentation.rs crates/heif-core/src/item/iso.rs "
                            "crates/native/hdr/alpha.rs crates/native/rgba.rs docs/guide/hdr.md "
                            "crates/native/gain_encode.rs crates/native/gain_encode/presentation.rs "
                            "benchmarks/c-api/p20_presentation.c benchmarks/c-api/p20_presentation.py "
                            "crates/native/gain_encode/display_card.rs benchmarks/c-api/test_p20_presentation.py "
                            "docs/p20-display.zh-CN.md docs/p20/display-cards.csv docs/p20/presentation.csv "
                            + layers + " " + wide)
            elif table == "features" and row.name in ("HEIC Apple 增益图解码", "XMP"):
                gap = gap.replace("未写入 Apple XMP 增益图。", "")
                gap = gap.replace("缺通用 XMP 读取、压缩与写入。", "未覆盖所有 XMP 压缩方式。")
                gap += (" P20 mux_derived_with_apple_gain_map 为 8 位 HEIC 底图关联独立 Y8 增益图和 XMP，"
                        "支持多层 Grid、iden 与 8/10/12 位 Alpha。19 份文件在两个库共 76 次读取一致。"
                        "独立合成 RGB16 最大差 1，Alpha16 一致。手机相册自动显示未验证。"
                        "15 张本地实拍的主图、增益图、HDR16 逐字节一致，" + results["apple"])
                evidence = ("crates/heif-core/src/pair/grid/derived.rs crates/heif-core/src/item/derived.rs "
                            "crates/native/hdr/apple_graphs.rs crates/native/hdr/alpha.rs "
                            "benchmarks/c-api/p20_apple.c benchmarks/c-api/p20_apple.py docs/p20/apple.csv "
                            "benchmarks/heic-hdr/p20_layers.py benchmarks/heic-hdr/p20_report.py "
                            "benchmarks/heic-hdr/layers.rs benchmarks/heic-hdr/README.md docs/p20/perf/apple-hdr.csv")
            elif table == "features" and row.name in ("AVIF ISO 增益图解码", "AVIF ISO HDR 合成"):
                gap = gap.replace("保留独立 AV1 增益图的 10 位码值", "保留独立、网格和身份派生增益图的 10 位码值")
                gap = gap.replace("三通道 RGB8 宽高可分别为底图的 1/8 至 2 倍，RGB10 仅支持独立等大增益图。",
                                  "三通道 RGB8 和 RGB10 宽高可分别为底图的 1/8 至 2 倍。")
                gap += (" P20 PQ 路径对底图、覆盖与增益子块分别按显示坐标处理，显式 "
                        "AvifTileTransforms::Stored 可复现 libavif 5fe987bb 的编码坐标。"
                        "两种口径各核对 48 组。该兼容模式子块变换后增益仍须为 4:2:0。"
                        "独立 RGB10 路径另核对 45 份 HEIC 与 AVIF，17 份严格 AVIF 核对原始平面。"
                        "固定 dav1d 1.5.1 在三台机器上验证 17 个输入。" + results["hdr"] +
                        "库自身计时止于底图、Alpha 和增益图就绪。整体峰值保留完整线性输出，整体耗时单列。")
                evidence = ("crates/native/hdr/libavif.rs crates/heif-avif/src/gain_scale.rs "
                            "crates/heif-avif/tests/alpha_gain/pq_tiles.rs crates/native/alpha_grid.rs "
                            "crates/heif-avif/src/native/owned.rs crates/native/hdr/alpha.rs "
                            "benchmarks/c-api/p20_pq.py benchmarks/c-api/p20_pq.c docs/p20/pq.csv "
                            + wide + " " + hdr_perf)
            elif table == "features" and row.name == "网格解码":
                gap += (" P20 标记明确的 Samsung 和 HDR Vivid 标量增益网格支持有序裁剪和方向。"
                        "Vivid 按原始 4:2:0 平面检查所有可见色度，覆盖奇数边界。"
                        "AVIF 宽字和透明层按带行距的目标行写入。三组生成网格各两份码流在单核和并行下输出相同。")
                evidence = ("crates/native/grid/scalar.rs crates/native/hdr/transformed.rs "
                            "crates/heif-heic/tests/huawei.rs crates/native/grid/mod.rs "
                            "docs/p20/perf/hdr-grid-cross.csv docs/p204-hdr.zh-CN.md")
            elif table == "features" and row.name == "动态插件":
                gap += (" P20 两种 HEVC 组合分别在 Linux 双平台离线复建，另验证 macOS ARM64 和 Windows GNU x86-64。"
                        "Linux SDK 动态库按需查询 x265 与 libaom，静态归档直接链接。"
                        "四个开发包的动态库及静态库均提供 466 个稳定接口，另验 MinGW 的 DLL 导入项。"
                        "显式与自动发现各验 16 轮、"
                        "8 个工作线程、32 次初始化与清理、64 次会话。")
                evidence = (linkage + " benchmarks/c-api/p203_plugins.sh docs/p20/distribution/plugins.csv "
                            "docs/p20/distribution/x86_64-discovery.sha256 docs/p20/distribution/aarch64-discovery.sha256")
            elif table == "features" and row.name == "色度转换选项":
                gap += (" P20 默认启用 sharpyuv-rs，新增 10 位、奇数宽高与单像素轴。按开关各验证 1,229,312 组，"
                        "关闭浮点乘加收缩后双平台原版已定义的分量全部一致。ARM64 默认编译时最大差 17 个 12 位码值，"
                        "Alpha 一致。公开样本强制滤波 544 组一致，32 组共同拒绝。")
                evidence = sharp + " " + edges
            elif table == "features" and row.name in ("叠加图", "ICC 配置"):
                gap += (" P20 支持为各层单独写入 RGB ICC，线性合成支持采样与参数曲线、A2B0 mft1/mft2。"
                        "HEIC 和 AVIF 共 8 项原版 C 客户端的配置、透明标志与可见 RGBA 一致。")
                evidence = ("crates/heif-core/src/icc.rs crates/heif-core/src/pair/grid/overlay.rs "
                            "crates/native/hdr/overlay.rs crates/native/grid/overlay/linear_tests/profiles.rs "
                            "benchmarks/c-api/p202_icc.c benchmarks/c-api/p202_icc.py docs/p20/p202-icc.csv")
            elif table == "features" and row.name == "网格编码":
                gap += (" P20 原生 AVIF 品牌、同位深透明尾块 36 组，严格 libavif 及两端 C 客户端 180 次逐码值吻合。"
                        "GridLayer 复用像素块压缩包，允许分开提交底图、8/10/12 位 Alpha 与 ISO 或 Apple 增益图。"
                        "6 份 10 位 Alpha ISO 文件和整图输入逐字节相同。")
                evidence = "benchmarks/c-api/p202_grid.py benchmarks/c-api/p192_avif.c docs/p20/p202-grid.csv " + layers
            elif table == "features" and row.name == "独立图块":
                gap += (" P20 decode_visible_tile_interpolated 按采样方向读取相邻色度，验证跨块插值、方向及透明度。"
                        "DerivedDecoder::components 按层读取独立图块。15 份文件对照原版，包含 libavif 的 4 份。"
                        "颜色块直接关联掩码时使用 GridDecoder。")
                evidence = "crates/native/grid/access/neighbors.rs crates/native/grid/access/tests/neighbors.rs " + layers
            elif table == "features" and row.name == "WebCodecs":
                gap += (" P20 分开验证配置和解码，单色静图 72 次显式回退与原版一致。"
                        "软件动画按块接收后完整索引，支持有限轮、非完整末轮和无限循环上限。"
                        "三个环境各 68 组，共 7200 帧。原生单色支持和显示色彩依浏览器而异。")
                evidence = web
            elif table == "test-details" and row.phase == "P19":
                phase = row.phase
                gap += " P20 另用 112 个状态和 7 组尺寸，覆盖 10 位及奇数边界。"
                evidence = edges
            else:
                continue
            paths = dict.fromkeys((row.evidence + " " + evidence + " docs/p20.zh-CN.md").split())
            tables[table][i] = replace(row, gap=gap, evidence=" ".join(paths), phase=phase)


def historical_features():
    """Keys reviewed in P19 through P23, irrespective of today's implementation."""
    with (BASE / "p19/gaps.csv").open(newline="") as f:
        keys = [(r["模块"], r["条目"]) for r in csv.DictReader(f)]
    if not keys or len(set(keys)) != len(keys):
        raise ValueError("Invalid P19 review inventory")
    return keys


def p21_audit():
    with (BASE / "p21/review.csv").open(newline="") as f:
        return list(csv.DictReader(f))


def p21(features):
    """Attach the reviewed scope without promoting a whole feature on one observation."""
    audit = p21_audit()
    rows = {(r["模块"], r["条目"]): r for r in audit}
    keys = set(historical_features())
    if set(rows) != keys or len(audit) != len(keys) or not keys <= {(r.group, r.name) for r in features}:
        raise ValueError("P21 requires each P19 review key exactly once")
    implementations = {
        "独立图块": ("RegionWriter::replace_tile 沿存储坐标路径定位 Grid 或二维 tili，"
                 "保留未编辑的编码包，拒绝修改共享路径。", "crates/heif-core/src/item/regions/write/tiles.rs"),
        "ICC 配置": ("RGB v4 支持 mAB 输入、mBA 或矩阵曲线目标，按感知、相对比色和饱和度选择。"
                  "未覆盖绝对比色和任意目标。", "crates/native/hdr/icc/pipeline.rs"),
        "HDR 转 SDR": ("HdrImage::to_icc16 支持 Clip 和 Reinhard，按显式目标亮度输出 RGB16。",
                      "crates/native/hdr/icc/target.rs"),
        "编解码器发现": ("内置 AOM 编码器优先级对齐为 60，每次枚举持有同一份插件列表。",
                       "crates/heif-capi/src/encoder.rs"),
        "进度与取消": ("逐块 Alpha 不再额外报告整图进度。", "crates/native/item_planes.rs"),
    }
    for i, row in enumerate(features):
        if (row.group, row.name) not in rows:
            continue
        record = rows[row.group, row.name]
        if record["上游位置"] != row.origin:
            raise ValueError(f"P21 upstream location changed for {row.name}")
        paths = row.evidence.split() + ["docs/p21/review.csv"]
        phase, gap = row.phase, row.gap
        if record["复核方式"] in ("新增对照", "Rust 专测"):
            phase = "P21"
            detail, source = implementations.get(row.name, ("", ""))
            if source:
                paths.append(source)
            if row.name == "ICC 配置":
                paths.extend(["docs/p21/icc-public.csv", "docs/p21/icc-random.csv"])
            gap += f' P21 {detail}{record["本次核验范围"]}。'
            report = record["对应报告或仓库路径"]
            paths.extend(["docs/p21.zh-CN.md", f"docs/{report}" if report.startswith("p21/") else report])
        features[i] = replace(row, gap=gap, phase=phase, evidence=" ".join(dict.fromkeys(paths)))

def p219_audit():
    with (BASE / "p219/review.csv").open(newline="") as f:
        return list(csv.DictReader(f))


def direct_calls(phase):
    """Index observed callers, keeping the ABI data object separate from functions."""
    with (BASE / phase / "direct.csv").open(newline="") as f:
        return list(csv.DictReader(f))


def p219(tables):
    # The audit batch and the original implementation milestone have different
    # meanings. Keep the latter for pure replays and link to the newer record.
    audit = p219_audit()
    details = {(r["模块"], r["条目"]): r for r in audit}
    features = tables["features"]
    keys = set(historical_features())
    if keys != set(details) or len(details) != len(audit):
        raise ValueError("P21.9 requires each P19 review key exactly once")
    with (BASE / "p219/regression.csv").open(newline="") as f:
        reports = {(r["panel"], r["file"]) for r in csv.DictReader(f)}

    additional = {
        "4:2:2 采样": "conversions",
        "4:4:4 采样": "conversions",
        "色度转换选项": "conversions",
        "轨道和时基": "players gst runs retained",
        "逐帧解码": "players gst delayed retained",
        "序列编码": "delayed players retained",
        "原始样本": "retained",
        "平面输出": "retained",
        "AV1 配置": "retained",
        "实验性金字塔": "retained",
        "实验性平铺图": "retained",
        "压缩": "retained",
        "轨道引用": "runs players retained",
        "流式输入": "runs players",
        "元数据轨道": "runs",
        "AVC": "archive x264-x86_64 x264-aarch64",
        "VVC": "archive vvc-x86_64 vvc-aarch64 vvc-planes-x86_64 vvc-planes-aarch64",
        "ICC 配置": "icc_read devices chart",
        "HDR 转 SDR": "devices chart",
        "WebCodecs": "webcodecs web-public web-playback",
        "JavaScript 绑定": "display",
        "公开 C ABI": "legacy sdks sdk-linux public",
        "动态插件": "plugin_cycles sdks",
        "初始化与版本": "plugin_cycles",
        "随附工具与集成": "offline default-sdk sdks sdk-linux",
    }
    updates = {
        "轨道和时基": "导出可指定独立空白帧。倒放区仅接受可独立解码的帧，保留正向区的参考关系。",
        "逐帧解码": "跨描述切换后可显式重试当前帧，保留原有播放轮次。",
        "非压缩图像": "支持单独编码和按块读取压缩 unci 透明层。",
        "多分量图像": "可查询 Grid 分量布局，并按 ID 读取同一 URI 的不同数值类型。",
        "替代后端": "允许按帧失败位置更新 HEVC、AV1 备选后端并显式重试。",
        "ICC 配置": "IccSource 支持实测 RGB 矩阵和查找表，增加绝对比色。仍拒绝不支持的多处理元素。",
        "HDR 转 SDR": "RGB 显示配置补充设备白点和黑位处理。测量色块仅用于拟合复核。",
        "WebCodecs": "原生失败后保留回退所需输入，并可取消等待中的显示回调。",
        "错误与警告": "对齐 v1 读取器的头部读、定位失败，按需读取数据包时仍返回独立错误。",
    }
    codecs = {
        ("AVC", "ffmpeg"): "支持完整帧的隔行织帧输出，不做去隔行。",
        ("AVC", "openh264"): "不支持的隔行输入显式拒绝。",
        ("JPEG", "libjpeg(-turbo)"): "补充四分量 CMYK 和 YCCK 的 RGB 输出。",
        ("JPEG", "ffmpeg"): "接受已转换且全不透明的 CMYK 输出，YCCK 明确拒绝。",
        ("JPEG2000", "OpenJPEG"): "静图支持无符号 RGB 调色板和分量重排。",
        ("JPEG2000", "ffmpeg"): "静图支持无符号 RGB 调色板和分量重排。",
    }
    for i, row in enumerate(features):
        if (row.group, row.name) not in details:
            continue
        record = details[row.group, row.name]
        if record["上游位置"] != row.origin or not all(record.values()):
            raise ValueError(f"P21.9 incomplete or stale review for {row.name}")
        proof = record["对应报告或仓库路径"]
        paths = row.evidence.split() + ["docs/p219/review.csv"]
        if proof.startswith(("docs/", "crates/", "bindings/", "benchmarks/")):
            paths.append(proof)
        else:
            if not all((f"reports-{arch}", proof) in reports for arch in ("aarch64", "x86_64")):
                raise ValueError(f"P21.9 missing dual-architecture evidence for {row.name}")
            paths.append("docs/p219/regression.csv")
        paths.extend("docs/p219/" + name + ".csv" for name in additional.get(row.name, "").split())
        gap = row.gap.replace("未覆盖绝对比色和任意目标。", "")
        gap = gap.replace("未覆盖显示器校准与动态亮度管理", "尚缺实机显示测量与动态亮度管理")
        gap = gap.replace("尚缺隔行解码及派生图", "仍缺派生图").replace("两组隔行输出仍拒绝", "编码仍拒绝两组隔行配置")
        gap = gap.replace("CMYK、高位深和派生图未覆盖", "高位深和派生图未覆盖")
        gap = gap.replace("，未实现索引色渲染", "")
        phase = row.phase
        if row.name in updates or row.name in ("AVC", "JPEG", "JPEG 2000"):
            phase = "P21"
            gap += f' {record["批次"]} {updates.get(row.name, "")}{record["本次核验范围"]}。'
        features[i] = replace(row, gap=gap, phase=phase, evidence=" ".join(dict.fromkeys(paths)))

    for i, row in enumerate(tables["codecs"]):
        paths = row.evidence.split()
        gap = row.gap
        if row.group in ("AVC", "JPEG", "JPEG2000", "HTJ2K", "VVC", "uncompressed"):
            paths.append("docs/p219/archive.csv")
        if row.group == "VVC":
            paths.extend(["docs/p219/vvc-planes-x86_64.csv", "docs/p219/vvc-planes-aarch64.csv"])
        elif row.group == "AVC" and row.name == "x264":
            paths.extend(["docs/p219/x264-x86_64.csv", "docs/p219/x264-aarch64.csv"])
        elif row.name == "WebCodecs":
            paths.extend(["docs/p219/display.csv", "docs/p219/web-playback.csv"])
        elif "解码" in row.detail and row.group in ("AVC", "JPEG", "JPEG2000", "HTJ2K", "uncompressed"):
            paths.append("docs/p219/codecs.csv")
            if note := codecs.get((row.group, row.name)):
                gap = gap.replace("未覆盖 CMYK 和高位深", "未覆盖高位深")
                gap = gap.replace("未覆盖索引色渲染和有符号像素交付", "未覆盖有符号像素交付")
                gap = gap.rstrip("。") + "。P21.6 " + note
        tables["codecs"][i] = replace(row, gap=gap, evidence=" ".join(dict.fromkeys(paths)))


def p22_audit():
    """The latest scoped observation for each partial feature, with its original date."""
    with (BASE / "p22/review.csv").open(newline="") as f:
        entries = list(csv.DictReader(f))
    previous = {(r["模块"], r["条目"]): r for r in p219_audit()}
    if len(entries) != len(previous) or set(previous) != {(r["模块"], r["条目"]) for r in entries}:
        raise ValueError("P22 must retain each historical review key exactly once")
    for row in entries:
        old = previous[row["模块"], row["条目"]]
        if not all(row.values()) or row["上游位置"] != old["上游位置"]:
            raise ValueError(f"Missing or stale P22 audit for {row['条目']}")
        if row == old:
            continue
        links = row["对应报告或仓库路径"].split()
        if not re.fullmatch(r"P22\.[1-5]", row["批次"]) or not links or any(
            not re.fullmatch(r"docs/p22/[a-z0-9_-]+\.csv", path) or not (ROOT / path).is_file()
            for path in links
        ):
            raise ValueError(f"Missing P22 report for {row['条目']}")
    return entries


def p22(tables):
    audit = {(r["模块"], r["条目"]): r for r in p22_audit()}
    # Replaying a test on another host does not change implementation history.
    updated = {
        "HEVC 配置", "图像引用", "任意辅助图", "缩略图", "深度图", "多图与主图选择",
        "Alpha 通道", "预乘 Alpha", "AVIF ISO 增益图封装", "AVIF ISO 增益图解码", "AVIF ISO HDR 合成",
        "网格解码", "网格编码", "逐帧解码", "流式输入", "资源限制", "插件 ABI", "进度与取消",
        "VVC", "AVC", "JPEG", "JPEG 2000", "WebCodecs", "JavaScript 绑定", "随附工具与集成",
    }
    proofs = {}
    for i, row in enumerate(tables["features"]):
        if (row.group, row.name) not in audit:
            continue
        record = audit[row.group, row.name]
        phase = row.phase
        paths = row.evidence.split() + ["docs/p22/review.csv"]
        gap = row.gap
        if record["批次"].startswith("P22."):
            proofs[row.name] = record["对应报告或仓库路径"].split()
            paths.extend(["docs/p22.zh-CN.md", *proofs[row.name]])
            gap = gap.rstrip("。") + f'。 {record["批次"]} {record["本次核验范围"]}。'
            if row.name in updated:
                phase = "P22"
        tables["features"][i] = replace(
            row, phase=phase, gap=gap, evidence=" ".join(dict.fromkeys(paths))
        )
    if missing := updated - proofs.keys():
        raise ValueError(f"Missing P22 feature evidence {missing}")

    backends = {
        ("AVC", "ffmpeg"): ("AVC", "完整帧可报告逐行、上场优先和下场优先。分离场仍拒绝。"),
        ("JPEG", "libjpeg(-turbo)"): ("JPEG", "5 份外部 CMYK 与 YCCK 输出与 Pillow 一致。"),
        ("JPEG", "ffmpeg"): ("JPEG", "支持不透明 GBRAP 和四分量 YCCK 的 YUVA444P 输出。未应用印刷设备 ICC。"),
        ("JPEG2000", "OpenJPEG"): ("JPEG 2000", "索引图支持直通透明度与调色板预乘 Alpha。"),
        ("JPEG2000", "ffmpeg"): ("JPEG 2000", "索引图支持直通透明度与调色板预乘 Alpha。"),
        ("VVC", "ffmpeg"): ("VVC", "9 组设置产生 8 份不同的码流，FFmpeg 与两版 VVdeC 标量输出逐平面一致。"),
        ("VVC", "vvdec"): ("VVC", "在 ARM64 上对 3.3.0 与 3.4.0-dev 使用标量。单独复核 SIMDe 分派和编译选项。"),
    }
    for i, row in enumerate(tables["codecs"]):
        if row.kind != "解码" or (row.group, row.name) not in backends:
            continue
        feature, note = backends[row.group, row.name]
        gap = row.gap.replace("，YCCK 明确拒绝", "").rstrip("。") + "。P22 " + note
        paths = row.evidence.split() + proofs[feature]
        tables["codecs"][i] = replace(row, gap=gap, evidence=" ".join(dict.fromkeys(paths)))

    api = {
        "heif_context_read_from_reader": "通用上下文",
        "heif_context_get_image_handle": "通用上下文",
        "heif_context_get_security_limits": "资源限制",
        "heif_decode_image": "公开 C ABI",
        "heif_register_decoder_plugin": "插件 ABI",
        "heif_track_decode_next_image": "插件 ABI",
        "heif_context_add_item_reference": "图像引用",
        "heif_context_add_item_references": "图像引用",
        "heif_context_get_item_references": "图像引用",
    }
    for i, row in enumerate(tables["api"]):
        if row.name in api:
            paths = row.evidence.split() + proofs[api.pop(row.name)]
            tables["api"][i] = replace(row, evidence=" ".join(dict.fromkeys(paths)))
    if api:
        raise ValueError(f"Unknown C calls in P22 {sorted(api)}")


def p23_audit():
    """Keep the full P22 cohort, including the portions without physical tests."""
    with (BASE / "p23/review.csv").open(newline="") as f:
        entries = list(csv.DictReader(f))
    previous = {(r["模块"], r["条目"]): r for r in p22_audit()}
    if len(entries) != len(previous) or set(previous) != {(r["模块"], r["条目"]) for r in entries}:
        raise ValueError("P23 must retain each reviewed feature exactly once")
    reports = set()
    for row in entries:
        old = previous[row["模块"], row["条目"]]
        if (not all(row.values()) or row["上游位置"] != old["上游位置"]
                or row["下一项测试"] == old["下一项测试"]
                or not re.fullmatch(r"P23\.[1-5]", row["批次"])):
            raise ValueError(f"Missing or stale P23 audit for {row['条目']}")
        links = row["对应报告或仓库路径"].split()
        if not links or len(links) != len(set(links)) or any(
            not re.fullmatch(r"docs/p23/[a-z0-9_-]+\.csv", path) or not (ROOT / path).is_file()
            for path in links
        ):
            raise ValueError(f"Missing P23 report for {row['条目']}")
        reports.update(Path(path).stem for path in links)
    with (BASE / "p23/linux.csv").open(newline="") as f:
        if missing := {r["panel"] for r in csv.DictReader(f)} - reports:
            raise ValueError(f"Missing P23 Linux evidence {sorted(missing)}")
    return entries


def p23(tables):
    audit = {(r["模块"], r["条目"]): r for r in p23_audit()}
    proofs = {r["条目"]: r["对应报告或仓库路径"].split() for r in audit.values()}
    # Updating a reference or compiling a consumer is distinct from
    # implementing the operation in the library.
    changed = {
        "主图索引", "图像引用", "多图与主图选择", "统一 ID", "紧凑 mini 格式", "品牌编辑",
        "AV1 配置", "HEVC 配置", "色度位置", "预乘 Alpha", "缩略图", "AVIF ISO HDR 合成", "旋转",
        "叠加图", "网格解码", "网格编码", "实验性平铺图", "实验性金字塔", "NCLX 读取", "NCLX 写入",
        "ICC 配置", "母版显示", "环境与白点亮度", "Exif", "XMP", "MIME 与 URI", "压缩",
        "相机模型", "传感器", "逐帧解码", "序列编码", "原始样本", "轨道引用", "蒙版", "AVC", "JPEG",
        "JPEG 2000", "HTJ2K", "非压缩图像", "多分量图像", "替代后端", "初始化与版本", "流式输入",
        "文件及回调输出", "诊断输出", "资源限制", "编解码器发现", "参数反射", "动态插件", "插件 ABI",
        "随附工具与集成",
    }

    def evidence(row, *files):
        return " ".join(dict.fromkeys(row.evidence.split() + list(files)))

    if missing := changed - proofs.keys():
        raise ValueError(f"Missing P23 feature evidence {missing}")
    for i, row in enumerate(tables["features"]):
        if row.name == "HEIC Apple 增益图解码":
            tables["features"][i] = replace(
                row, phase="P23", evidence=evidence(row, "docs/p23/p233-orientation.csv",
                                                   "crates/heif-core/src/item/exif.rs"),
                gap=row.gap.rstrip("。") + "。 P23.3 从 Apple 旧版 MakerNote 读取增益参数。"
                    "11 张方向 3、5、8 实拍核对采样中心和显示方向，HDR16 最大差 1。"
            )
        if (row.group, row.name) not in audit:
            continue
        entry = audit.pop((row.group, row.name))
        scope = f'{entry["批次"]} {entry["本次核验范围"]}。{entry["剩余限制"]}。'
        tables["features"][i] = replace(
            row, phase="P23" if row.name in changed else row.phase,
            gap=scope + " 此前记录　" + row.gap,
            evidence=evidence(row, "docs/p23/review.csv", "docs/p23.zh-CN.md", *proofs[row.name])
        )
    if audit:
        raise ValueError(f"Unmatched P23 features {sorted(audit)}")

    backends = {
        ("解码", "AVC", "ffmpeg"): ("AVC", "支持 avc1 与 avc3 分离场、场序和按第二场时间戳跳转。"),
        ("解码", "HEIC", "WebCodecs"): ("WebCodecs", "配置声明与实际解码分开验证。没有硬件解码结论。"),
        ("解码", "JPEG", "libjpeg(-turbo)"): ("JPEG", "支持四墨版覆盖率、显式极性和受支持设备配置的 sRGB 转换。"),
        ("解码", "JPEG", "ffmpeg"): ("JPEG", "对照四分量输入。设备 ICC 的独立墨版路径使用 libjpeg-turbo。"),
        ("解码", "JPEG2000", "OpenJPEG"): ("JPEG 2000", "有符号索引与混合位宽列支持严格及夹取策略。"),
        ("编码", "HTJ2K", "OpenJPH"): ("HTJ2K", "非零原点和抽样分量按分辨率组织质量层。"),
        ("解码", "HTJ2K", "OpenJPEG"): ("HTJ2K", "252 组按层、按分辨率和边缘块结果一致。"),
        ("解码", "uncompressed", "built-in"): ("非压缩图像", "主辅分块独立读入并复核局部范围及临时预算。"),
        ("解码", "VVC", "vvdec"): ("VVC", "ARM64 的 GCC 默认优化仍有 5 条不同码流不一致。保留标量。"),
    }
    for i, row in enumerate(tables["codecs"]):
        if info := backends.pop((row.kind, row.group, row.name), None):
            name, note = info
            gap = row.gap.replace("分离场仍拒绝。", "").rstrip("。")
            tables["codecs"][i] = replace(row, gap=gap + "。P23 " + note,
                                         evidence=evidence(row, *proofs[name]))
    if backends:
        raise ValueError(f"Unmatched P23 codecs {sorted(backends)}")

    calls = {
        "heif_init": "初始化与版本", "heif_deinit": "初始化与版本",
        "heif_load_plugin": "动态插件", "heif_load_plugins": "动态插件", "heif_unload_plugin": "动态插件",
        "heif_check_filetype": "格式探测", "heif_context_read_from_reader": "替代后端",
        "heif_context_get_primary_image_handle": "通用上下文", "heif_context_get_image_handle": "主图索引",
        "heif_context_get_list_of_top_level_image_IDs": "多图与主图选择",
        "heif_context_get_security_limits": "资源限制", "heif_context_debug_dump_boxes_to_file": "诊断输出",
        "heif_context_get_entity_groups": "实体组", "heif_context_get_item_references": "图像引用",
        "heif_context_get_region_item": "蒙版", "heif_context_encode_grid": "网格编码",
        "heif_context_set_max_decoding_threads": "后端线程",
        "heif_item_get_item_data": "主图数据区间", "heif_item_get_item_name": "通用 item",
        "heif_item_get_properties_of_type": "属性关联", "heif_item_get_property_raw_data": "自定义属性",
        "heif_image_handle_get_list_of_auxiliary_image_IDs": "任意辅助图",
        "heif_image_handle_get_list_of_thumbnail_IDs": "缩略图",
        "heif_image_handle_get_preferred_decoding_colorspace": "图像尺寸与位深",
        "heif_image_extract_area": "区域和填充", "heif_image_scale_image": "缩放",
        "heif_image_get_bits_per_pixel_range": "平面输出", "heif_image_is_premultiplied_alpha": "预乘 Alpha",
        "heif_track_get_references_from_track": "轨道引用", "heif_track_decode_next_image": "替代后端",
        "heif_decode_image": "公开 C ABI", "heif_register_decoder_plugin": "插件 ABI",
        "heif_get_decoder_descriptors": "编解码器发现", "heif_encoder_parameter_get_name": "参数反射",
    }
    for i, row in enumerate(tables["api"]):
        if name := calls.pop(row.name, None):
            tables["api"][i] = replace(row, evidence=evidence(row, *proofs[name]))
    if calls:
        raise ValueError(f"Unknown C calls in P23 {sorted(calls)}")
    for i, row in enumerate(tables["bindings"]):
        if row.kind == "Go 接口" and row.name in ("ReadFromMemory", "DecodeImage"):
            tables["bindings"][i] = replace(row, evidence=evidence(row, *proofs["Go 绑定"]))
    for i, row in enumerate(tables["cpp"]):
        if row.name.startswith(("read_from_file(", "get_primary_image_handle(", "decode_image(")):
            tables["cpp"][i] = replace(row, evidence=evidence(row, "docs/p23/p235-history.csv",
                                                              "docs/p23/p235-owners.csv"))
