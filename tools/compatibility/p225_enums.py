#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compile exhaustive downstream matches at public enum paths, including re-exports."""

import argparse
import csv
import json
import re
from pathlib import Path
import subprocess


def require(value, reason):
    if not value:
        raise ValueError(reason)


def walk_public(root, kind, register):
    docs = {p.stem: json.loads(p.read_bytes()) for p in (root / "target/doc").glob("heif*.json")}
    require(
        len(docs) == 11 and {doc["format_version"] for doc in docs.values()} == {37},
        "expected all Rust 1.85 rustdoc JSON files",
    )

    def walk(prefix, doc, module):
        index = doc["index"]
        for key in module["items"]:
            item = index[str(key)]
            if item["visibility"] != "public":
                continue
            name = item["name"]
            glob = False
            if "use" in item["inner"]:
                use = item["inner"]["use"]
                name = use["name"]
                glob = use["is_glob"]
                target = str(use["id"])
                if target not in index:
                    other = doc["paths"].get(target, {})
                    if other.get("kind") == kind:
                        crate, *_, typ = other["path"]
                        owner = docs[crate]
                        [original] = [
                            v
                            for v in owner["index"].values()
                            if v["crate_id"] == 0 and v["name"] == typ and kind in v["inner"]
                        ]
                        register(prefix + "::" + name, owner, original)
                    continue
                item = index[target]
            path = prefix if glob else prefix + "::" + name
            if "module" in item["inner"]:
                walk(path, doc, item["inner"]["module"])
            elif kind in item["inner"]:
                register(path, doc, item)

    for name, doc in docs.items():
        walk(name, doc, doc["index"][str(doc["root"])]["inner"]["module"])


def enums(root):
    out = {}

    def register(path, doc, item):
        shape = item["inner"]["enum"]
        require(not shape["has_stripped_variants"], f"hidden variants at {path}")
        variants = []
        for key in shape["variants"]:
            variant = doc["index"][str(key)]
            kind = variant["inner"]["variant"]["kind"]
            if kind == "plain":
                pattern = ""
            elif "tuple" in kind:
                require(None not in kind["tuple"], f"hidden tuple fields at {path}")
                pattern = "(" + ", ".join("_" for _ in kind["tuple"]) + ")"
            else:
                require("struct" in kind, "unknown enum shape")
                require(not kind["struct"]["has_stripped_fields"], f"hidden fields at {path}")
                fields = sorted(doc["index"][str(n)]["name"] for n in kind["struct"]["fields"])
                parts = [f"{name}: _" for name in fields]
                if "#[non_exhaustive]" in variant["attrs"]:
                    parts.append("..")
                pattern = " { " + ", ".join(parts) + " }"
            variants.append(variant["name"] + pattern)
        require(path not in out and variants, f"ambiguous enum {path}")
        out[path] = (tuple(variants), "#[non_exhaustive]" in item["attrs"])

    walk_public(root, "enum", register)
    return out


def compile_errors(root, source, label):
    metadata = [json.loads(line) for line in (root / "metadata.jsonl").read_text().splitlines()]
    args = [
        "rustc",
        "--edition=2024",
        "--crate-type=lib",
        "--emit=metadata",
        "--error-format=json",
        "-L",
        f"dependency={root}/target/debug/deps",
        "-o",
        root / f"client-{label}.rmeta",
        "-",
    ]
    for obj in metadata:
        name = obj.get("target", {}).get("name", "")
        if obj["reason"] == "compiler-artifact" and name.startswith("heif_"):
            [file] = [p for p in obj["filenames"] if p.endswith(".rmeta")]
            args += ["--extern", name + "=" + file]
    result = subprocess.run(args, input=source, capture_output=True, text=True, timeout=90)
    if result.returncode == 0:
        return []
    errors = [
        x for x in map(json.loads, result.stderr.splitlines()) if x["level"] == "error" and x.get("code")
    ]
    require(errors, result.stderr[:1100])
    return errors


def compile_client(root, source, label, missing=None):
    errors = compile_errors(root, source, label)
    if not errors:
        require(not missing, "expected a source migration")
        return
    if not missing or any(x["code"]["code"] != "E0004" for x in errors):
        raise ValueError(str(errors[0]["message"]))
    found = set()
    for error in errors:
        lines = {s["line_start"] for s in error["spans"] if s["is_primary"]}
        require(len(lines) == 1, error["message"])
        line = lines.pop()
        require(line in missing and missing[line] in error["message"], error["message"])
        found.add(line)
    require(found == missing.keys() and len(errors) == len(found), "wrong compile-fail diagnostics")


def client(catalog):
    rows = []
    for n, (path, (variants, open_)) in enumerate(sorted(catalog.items())):
        arms = [f"{path}::{p} => ()," for p in variants]
        if open_:
            arms.append("_ => (),")
        rows.append(f"pub fn client_{n}(input: &{path}) {{ match input {{ {' '.join(arms)} }} }}")
    return "\n".join(rows) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("work", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    v2, dev, p23, p24, current = [enums(args.work / d) for d in ("base", "p214", "p23", "p24", "candidate")]
    changes = {"heif_core::uncompressed::Interleave": "MultiY"}
    for label, items in [("base", v2), ("p214", dev), ("p23", p23), ("p24", p24), ("candidate", current)]:
        require(items and items.keys() <= current.keys(), f"{label} lost a public enum")
        source = client(items)
        compile_client(args.work / label, source, label)
        if label == "candidate":
            continue
        expected = {} if label == "p24" else changes.copy()
        if label == "p214":
            expected.update({f"{name}::IccIntent": "AbsoluteColorimetric" for name in ("heif_heic", "heif_avif")})
        diff = {key for key, value in items.items() if current[key] != value}
        require(diff == expected.keys(), f"{label}: review enum changes {diff}")
        for key, variant in expected.items():
            variants, open_ = items[key]
            actual, new_open = current[key]
            require(not open_ and not new_open and list(actual) == [*variants, variant], key)
        missing = {i: expected[k] for i, k in enumerate(sorted(items), 1) if k in expected}
        compile_client(args.work / "candidate", source, label, missing)
        replaced = {**items, **{k: current[k] for k in diff}}
        compile_client(args.work / "candidate", client(replaced), "upgrade-" + label)
    # Exercise the published migration example, not only generated patterns.
    guide = Path(__file__).resolve().parents[2] / "docs/upgrading-0.3.md"
    [uyvy, example] = re.findall(r"^```rust\n(.*?)^```", guide.read_text(), re.M | re.S)
    require("Layout::multi_y(" in uyvy, "missing packed image example")
    compile_client(args.work / "candidate", uyvy, "uyvy")
    require("use heif_heic::IccIntent;" in example, "missing upgrade example")
    for crate in ("heif_heic", "heif_avif"):
        compile_client(args.work / "candidate", example.replace("heif_heic::", crate + "::"), crate)
    args.output.parent.mkdir(exist_ok=True, parents=True)
    with args.output.open("w", newline="") as f:
        writer = csv.writer(f, lineterminator="\n")
        writer.writerow("path v020 p214 p23 p24 candidate non_exhaustive patterns".split())
        for path, (patterns, open_) in sorted(current.items()):

            def status(old):
                if path not in old:
                    return "absent"
                return "E0004" if old[path] != current[path] else "compiled"

            writer.writerow(
                [path, status(v2), status(dev), status(p23), status(p24), "compiled", int(open_), " | ".join(patterns)]
            )
    print(
        f"{len(v2)} release, {len(dev)} development, {len(current)} current enum paths. Migration checked."
    )


if __name__ == "__main__":
    main()
