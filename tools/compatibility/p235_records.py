#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compile downstream patterns and literals for public Rust structures."""

import argparse
import csv
from dataclasses import dataclass
from pathlib import Path

from p225_enums import compile_errors, require, walk_public

P24 = {
    "heif_core::uncompressed::Layout": "multi_y_order",
    "heif_core::HevcSps": "separate_colour_plane",
    "heif_avif::TemporalFrame": "spatial_id",
}
ADDED = {
    **P24,
    "heif_core::TiledLayout": "extra_dimensions",
    "heif_core::jpeg2000::Codestream": "quality_layers",
    "heif_j2k::Codestream": "quality_layers",
}


@dataclass(frozen=True)
class Shape:
    fields: tuple
    construction: str
    params: str


def records(root):
    out = {}

    def register(path, doc, item):
        declaration = item["inner"]["struct"]
        args = []
        for p in declaration["generics"]["params"]:
            param = p["kind"]
            if "lifetime" in param:
                args.append("'a")
            elif "type" in param and param["type"]["default"] is None:
                require(not param["type"]["bounds"], f"check constraints on {path}")
                args.append("u8")
            else:
                require("type" in param, f"unsupported parameter {path}")
        params = "<" + ", ".join(args) + ">" if args else ""
        fields = ()
        construction = "type"
        kind = declaration["kind"]
        if "plain" in kind:
            spec = kind["plain"]
            members = [doc["index"][str(k)] for k in spec["fields"]]
            fields = tuple(sorted(m["name"] for m in members if m["visibility"] == "public"))
            if fields:
                closed = (
                    not spec["has_stripped_fields"]
                    and len(members) == len(fields)
                    and "#[non_exhaustive]" not in item["attrs"]
                )
                construction = "literal" if closed else "pattern"
        else:
            require("tuple" in kind and not any(k is not None for k in kind["tuple"]), path)
        require(path not in out, f"duplicate public struct path: {path}")
        out[path] = Shape(fields, construction, params)

    walk_public(root, "struct", register)
    return out


def source(rows, literal):
    statements = []
    for i, (path, spec) in enumerate(sorted(rows.items())):
        ty = path + spec.params
        head = f"pub fn client_{i}<'a>(v: {ty}) -> {ty}"
        if spec.construction == "type":
            body = "v"
        elif literal and spec.construction == "literal":
            members = ", ".join(f"{k}: v.{k}" for k in spec.fields)
            body = f"{path} {{ {members} }}"
        else:
            members = ", ".join(f"{k}: _" for k in spec.fields)
            suffix = ", .." if spec.construction == "pattern" else ""
            body = f"let {path} {{ {members}{suffix} }} = &v; v"
        statements.append(f"{head} {{ {body} }}")
    return "\n".join(statements) + "\n"


def verify(root, rows, label, changed):
    for literal, code in [(True, "E0063"), (False, "E0027")]:
        errors = compile_errors(root, source(rows, literal), f"shape-{label}-{code}")
        rejected = []
        keys = sorted(rows)
        for error in errors:
            require(error["code"]["code"] == code, error["message"])
            lines = {s["line_start"] for s in error["spans"] if s["is_primary"]}
            require(len(lines) == 1, error["message"])
            path = keys[lines.pop() - 1]
            require(path in changed and ADDED[path] in error["message"], f"{path}: {error['message']}")
            rejected.append(path)
        require(sorted(rejected) == sorted(changed), f"{label}: unexpected {code} migrations {rejected}")


def main(work, output):
    current = records(work / "candidate")
    verify(work / "candidate", current, "candidate", set())
    results = {}
    for old in ("base", "p22", "p23", "p24"):
        rows = records(work / old)
        require(rows.keys() <= current.keys(), f"lost public structs: {rows.keys() - current.keys()}")
        changed = {k for k in rows if current[k] != rows[k]}
        expected = {"p23": P24.keys(), "p24": set()}.get(old, ADDED.keys() & rows.keys())
        require(changed == expected, f"{old}: review public changes {changed}")
        for key in changed:
            require(set(current[key].fields) == set(rows[key].fields) | {ADDED[key]}, key)
        verify(work / old, rows, old, set())
        verify(work / "candidate", rows, old, changed)
        updated = rows | {k: current[k] for k in changed}
        verify(work / "candidate", updated, "upgrade-" + old, set())
        results[old] = {k: "E0027 E0063" if k in changed else "compiled" for k in rows}
    with output.open("w", newline="") as f:
        writer = csv.writer(f, lineterminator="\n")
        writer.writerow("path v020 p22 p23 p24 probe public_fields added_field candidate".split())
        for path, spec in sorted(current.items()):
            writer.writerow(
                [
                    path,
                    *(r.get(path, "absent") for r in results.values()),
                    spec.construction,
                    " ".join(spec.fields),
                    ADDED.get(path, ""),
                    "compiled",
                ]
            )
    print(len(current), "struct paths checked. Added-field migrations:", *ADDED)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("work", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    main(args.work, args.output)
