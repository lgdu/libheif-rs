# SPDX-License-Identifier: LGPL-3.0-or-later
"""Assess conditional declarations, the frozen configuration backlog and disabled cases."""
import csv
from dataclasses import replace
from hashlib import sha256
import io
from pathlib import Path

from catalog import ROOT

DIR = ROOT / "docs/p25"
DECISIONS = Path(__file__).with_name("p25-config.tsv")
START = "0637b8a191c991a105856e4245fd672b089d0b7677ce3a5725cb24fbb5fe8aa7"
FIELDS = "模块 条目 入口 实现状态 验证状态 验收范围 补充证据".split()


def read(path, **options):
    with path.open(newline="", encoding="utf-8") as inp:
        return list(csv.DictReader(inp, **options))


def index(rows, *keys):
    result = {}
    for row in rows:
        key = tuple(row[k] for k in keys)
        if key in result:
            raise ValueError(f"Duplicate P25 record {key}")
        result[key] = row
    return result


def assessed(row, note, files, impl="已实现", check="已验证"):
    evidence = " ".join(dict.fromkeys([*files.split(), *row.evidence.split()]))
    return replace(row, phase="P25", implementation=impl, verification=check, gap=note, evidence=evidence)


def configs(path=DECISIONS):
    archive = DIR / "config-baseline.csv"
    if sha256(archive.read_bytes()).hexdigest() != START:
        raise ValueError("Unexpected pre-P25 configuration inventory")
    before = index(read(archive), "module", "name")
    verdicts = index(read(path, delimiter="\t", quoting=csv.QUOTE_NONE), "模块", "条目")
    if before.keys() != verdicts.keys():
        raise ValueError("P25 must review exactly the frozen configuration keys")
    # Build and allocator observations are factual columns. Neither a
    # matching default nor a working adapter grants a passing verdict.
    builds = index(read(DIR / "p25-build.csv"), "module", "name", "profile")
    defaults = index(read(DIR / "p25-defaults.csv"), "module", "name")
    for key, old in before.items():
        record = verdicts[key]
        if list(record) != FIELDS or not all(record.values()):
            raise ValueError(f"Incomplete configuration assessment {key}")
        note = record["验收范围"]
        proof = ["tools/compatibility/p25-config.tsv"]
        if record["补充证据"] != "-":
            proof.extend(record["补充证据"].split())
        result = dict(模块=key[0], 条目=key[1], 上游位置=old["origin"], 入口=record["入口"],
                      旧实现=old["implementation"], 旧验证=old["verification"],
                      实现状态=record["实现状态"], 验证状态=record["验证状态"])
        observations = dict(原版默认="", Rust默认="", 原版开启加载="", Rust开启加载="",
                            Rust关闭SharpYUV="", 预设原版共有键占比="", 预设Rust共有键占比="")
        if key[0].endswith("CMakeLists.txt") and record["入口"] != "上游专用":
            base, plugins = (builds[(*key, mode)] for mode in ("default", "loader-on"))
            observations.update(原版默认=base["libheif"], Rust默认=base["rust"],
                                原版开启加载=plugins["libheif"], Rust开启加载=plugins["rust"])
            proof.append("docs/p25/p25-build.csv")
        elif key[0] == "CMakePresets.json":
            preset = builds[(*key, "preset")]
            observations.update(预设原版共有键占比=preset["libheif"], 预设Rust共有键占比=preset["rust"])
            proof.append("docs/p25/p25-build.csv")
        elif key in defaults:
            default = defaults[key]
            observations.update(原版默认=default["libheif"], Rust默认=default["rust"],
                                Rust关闭SharpYUV=default["rust_without_sharp"])
            proof.append("docs/p25/p25-defaults.csv")
        yield {**result, **observations, "验收范围": note,
               "本期依据": " ".join(dict.fromkeys(proof))}


def configurations(rows):
    decisions = {(r["模块"], r["条目"]): r for r in configs()}
    for i, row in enumerate(rows):
        key = row.group, row.name
        if key not in decisions:
            if row.verification != "已验证":
                raise ValueError(f"Unreviewed configuration {key}")
            continue
        r = decisions.pop(key)
        if (row.origin, row.implementation, row.verification) != (r["上游位置"], r["旧实现"], r["旧验证"]):
            raise ValueError(f"Changed baseline for {key}")
        rows[i] = assessed(row, f'{r["入口"]}。{r["验收范围"]}', r["本期依据"],
                           r["实现状态"], r["验证状态"])
    if decisions:
        raise ValueError(f"Missing P25 configuration declarations {list(decisions)}")


def export(rows):
    current = {(r.group, r.name): r for r in rows}
    out = io.StringIO()
    writer = csv.writer(out, lineterminator="\n")
    for i, record in enumerate(configs()):
        row = current[record["模块"], record["条目"]]
        if (row.implementation, row.verification) != (record["实现状态"], record["验证状态"]):
            raise ValueError(f"Published configuration status differs for {row.name}")
        if i == 0:
            writer.writerow([*record, "全部依据"])
        writer.writerow([*record.values(), row.evidence])
    return out.getvalue()


def declarations(rows):
    variants = index(read(DIR / "p25-headers.csv"), "link", "experimental", "symbol")
    symbols = {r.name for r in rows if r.kind in {"实验函数", "扩展声明"}}
    if len(variants) != 6 * len(symbols) or len(symbols) != 21:
        raise ValueError("Conditional declaration inventory changed")
    proof = "docs/p25/p25-headers.csv benchmarks/c-api/p25/header_profile.py CMakeLists.txt "
    for i, row in enumerate(rows):
        if row.name not in symbols:
            continue
        for link in ("public", "shared", "static"):
            for flag in ("0", "1"):
                r = variants[link, flag, row.name]
                if row.group == "plugin":
                    expected = "-" if link == "shared" else "OBJECT:16"
                else:
                    enabled = flag == "1" and (link != "shared" or row.kind == "实验函数")
                    expected = "FUNC" if enabled else "-"
                if r["stable"] != "466" or (r["upstream"], r["rust"]) != (expected, expected):
                    raise ValueError(f"Unexpected conditional symbol {r}")
        if row.group == "plugin":
            note = "heif_plugin.h 可写错误对象。桌面归档与非隐藏动态库核对类型、大小、错误码、初始文案和写回。默认动态库不公开。"
            files = "crates/heif-capi/src/lib.rs benchmarks/c-api/p25/headers.c benchmarks/c-api/p201_linkage.py"
        elif row.kind == "扩展声明":
            note = ("需实验图像开关，并使用静态归档或关闭符号隐藏。原版 C 客户端交叉检查相机内外参、错误和独立释放。"
                    "非方图像的纵向焦距按原版写入与读回规则验证。")
            files = ("crates/heif-capi/src/encode/author/camera.rs benchmarks/c-api/p25/headers.c "
                     "docs/p25/p25-camera.csv")
        elif row.name == "heif_context_add_tiled_image":
            note = "实验图像开关启用。核对二维图块、附加轴、Alpha、零切片、坐标边界和全部切片的累计预算。"
            files = "crates/heif-capi/src/encode/derived.rs docs/p24/p24-slices.csv docs/p25/p25-tiles.csv"
        else:
            note = ("实验图像开关启用。原版 C++ 客户端核对三层 HEIC、AVIF 金字塔、混合 Grid 与全 Grid 的读写和释放。"
                    "原版有 16 组整网格在保存前返回零尺寸。只对成功写出的文件逐层核对原生平面。")
            files = ("crates/heif-capi/src/encode/pyramid.rs benchmarks/c-api/p25/pyramid.cc "
                     "docs/p25/p25-pyramid.csv")
        rows[i] = assessed(row, note, proof + files)


def disabled(rows):
    replay = index(read(DIR / "p25-disabled.csv"), "line", "provider", "pixels")
    seen = set()
    for i, row in enumerate(rows):
        if row.verification != "上游停用":
            continue
        line = row.origin.split("#L")[-1]
        for provider in ("libheif", "rust"):
            for pattern in ("zero", "maximum", "gradient"):
                key = line, provider, pattern
                if replay[key]["result"] != "ok" or replay[key]["name"] != row.name:
                    raise ValueError(f"Disabled test replay mismatch {key}")
                seen.add(key)
        rows[i] = assessed(row, "原版 #if 0。独立移植并用零、最大值和渐变输入重放两套库，"
                          "不计入上游启用的 546 个用例。", "docs/p25/p25-disabled.csv "
                          "benchmarks/c-api/p25/disabled.cc benchmarks/c-api/p25/disabled.py",
                          "已移植", "上游停用")
    if len(seen) != 12 or seen != replay.keys():
        raise ValueError("Unexpected disabled case inventory")


def apply(tables):
    configurations(tables["config"])
    declarations(tables["api"])
    disabled(tables["test-cases"])
