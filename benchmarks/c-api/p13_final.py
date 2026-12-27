# SPDX-License-Identifier: LGPL-3.0-or-later
"""Re-run the last 209 client contracts in both languages and on both DSOs."""
import argparse
from collections import defaultdict
import difflib
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

from author import run
from compare import require
from p134 import write
from p134_calls import header
from p135 import LANGUAGES, PROVIDERS, sha
from release_report import ARCHES, DOCS, read

PHASES = {"p136": 69, "p137": 71, "p138": 69}


def scope():
    old = {r["符号"]: r["模块"] for r in read(DOCS / "c-review.csv") if r["验证状态"] == "局部验证"}
    for r in read(DOCS / "p135-calls.csv"):
        del old[r["symbol"]]
    require(len(old) == 209, "wrong scope")
    for name, group in sorted(old.items()):
        phase = ("p136" if group in ("color", "regions", "encoding") else
                 "p137" if group in ("image", "image_handle", "items", "aux_images") else "p138")
        yield name, (phase, group)


def build(d, prefix, phase, lang, trace):
    exe = d / (phase + "-" + lang + ("-trace" if trace else ""))
    compiler = ([os.getenv("CC", "cc"), "-std=c11"] if lang == "c" else
                [os.getenv("CXX", "c++"), "-std=c++17", "-x", "c++"])
    if trace:
        compiler.extend(["-include", str(d / "calls.h"), f'-DP134_CLIENT="{lang}"'])
    source = Path(__file__).with_name(phase + ".c")
    subprocess.run([*compiler, "-O2", "-Wall", "-Wextra", "-Werror", "-Wno-unused-function",
                    "-Wno-deprecated-declarations", "-fPIC", f"-I{prefix}/include", source,
                    f"-L{prefix}/lib", "-lheif", "-ldl", "-lm", "-o", exe], check=True)
    return exe


def exercise(d, args, phase, names):
    base = args.prefix / "lib/libheif.so.1"
    libs = {"upstream": args.extra, "rust": args.rust}
    observed = {}
    reached = defaultdict(set)
    header(d, names, {"P134_BASE": base, "P134_EXTRA": args.extra, "P134_RUST": args.rust})
    log = d / "reached.log"
    log.write_text("")
    for trace in (False, True):
        programs = {language: build(d, args.prefix, phase, language, trace) for language in LANGUAGES}

        def test(lang, provider, label, *params):
            buf = run(programs[lang], libs[provider], *params).decode()
            if trace:
                for row in log.read_text().splitlines():
                    owner, slot, language = row.split()
                    require(owner == str(PROVIDERS.index(provider) + 1) and language == lang, "wrong DSO")
                    reached[names[int(slot)], lang, provider].add(label)
                log.write_text("")
            else:
                expected = observed.setdefault(label, buf)
                diff = difflib.unified_diff(expected.splitlines(), buf.splitlines(), lineterm="")
                require(buf and expected == buf, f"{phase} {label} {provider} {lang}\n" + "\n".join(diff))

        for lang in LANGUAGES:
            for provider in PROVIDERS:
                if phase == "p137":
                    test(lang, provider, "direct", "direct")
                if phase == "p138":
                    test(lang, provider, "direct", "direct", d / "tmp.avif",
                         (args.work / "fixtures/codec.so").resolve(strict=True))
                for fmt in {"p136": ["heic", "avif", "aom"], "p137": ["heic", "avif"], "p138": ["avif"]}[phase]:
                    path = d / f"{provider}-{lang}.{fmt}"
                    extra = [] if phase == "p138" else [str(int(fmt == "avif"))]
                    if fmt == "aom":
                        extra = ["2", (args.work / "aom-plugins/encoder.so").resolve(strict=True)]
                    test(lang, provider, "write-" + fmt, "write", path, *extra)
                    if fmt == "aom":
                        extra = ["2", (args.work / "aom-plugins/decoder.so").resolve(strict=True)]
                    require(path.stat().st_size > 0, "no output")
                    for reader in LANGUAGES:
                        for lib in PROVIDERS:
                            test(reader, lib, f"read-{fmt}-{provider}-{lang}", "read", path, *extra)
    calls = {}
    for name in names:
        result = []
        for lang in LANGUAGES:
            a, b = (reached[name, lang, p] for p in PROVIDERS)
            require(a and a == b, f"{phase}: {name} {lang} {a} != {b} or missing")
            result.append(" ".join(sorted(a)))
        calls[name] = result
    return calls, [(phase, k, i, v) for k, text in observed.items() for i, v in enumerate(text.splitlines())]


def panel(args):
    expected = dict(scope())
    rows, details = [], []
    for phase, count in PHASES.items():
        if args.phase and phase != args.phase:
            continue
        names = [n for n, (p, _) in expected.items() if phase == p]
        require(len(names) == count, phase)
        with TemporaryDirectory(dir=args.work) as tmp:
            calls, obs = exercise(Path(tmp), args, phase, names)
        rows.extend((phase, expected[n][1], n, *calls[n]) for n in names)
        details.extend(obs)
        print(phase, len(calls), "symbols,", len(obs), "observations")
    stem = args.phase or "p13-final"
    write(args.work / (stem + "-calls.csv"), "phase module symbol c cxx", rows)
    write(args.work / (stem + "-results.csv"), "phase case line value", details)


def check_boundaries(panel, arch):
    plugin = read(panel / "p13-plugin.csv")
    expected = {(version, writer, reader, "full", "0/0", "match")
                for version in ("v5", "v6") for writer in ("extra", "rust") for reader in ("extra", "rust")}
    expected.update((version, "extra", reader, "dummy", "11/6003", "none")
                    for version in ("v5", "v6") for reader in ("extra", "rust"))
    require(len(plugin) == 12 and {tuple(r.values()) for r in plugin} == expected, "plugin drift")
    probes = read(panel / "p13-boundaries.csv")
    libs = ("original", "rust")
    expected = {(group, case, writer, reader) for writer in libs for reader in libs
                for group, cases in (("sequence", ("metadata-1024",)), ("sensor", ("sensor-avif", "sensor-heic", "sensor-unci")),
                                     ("plugin", ("delay-48", "delay-49", "delay-50"))) for case in cases}
    checks = {}
    for row in probes:
        key = (row["group"], row["case"], row["writer"], row["reader_or_test"])
        value = row["observation"]
        require(row["arch"] == arch and key in expected and value and
                checks.setdefault(key[1], value) == value, f"unexpected observation {key}")
        expected.remove(key)
    require(not expected, "missing boundary probes")
    return checks


def reconcile(root, output):
    rows, fingerprints = [], {}
    for arch in ARCHES:
        panel = root / ("reports-" + arch)
        checks = check_boundaries(panel, arch)
        require(fingerprints.setdefault("boundaries", checks) == checks, "different boundary results")
        calls = read(panel / "p13-final-calls.csv")
        results = read(panel / "p13-final-results.csv")
        masks = read(panel / "p13-mask.csv")
        variants = ["upstream", "release", "release-noplugins", "static"]
        combinations = {(x, writer, y, r) for x in variants for y in variants
                        for writer in LANGUAGES for r in LANGUAGES}
        require(len(masks) == 64 and {(row["writer"], row["language"], row["reader"], row["client"])
                                       for row in masks if row["bytes"] == "1541"} == combinations,
                "missing mski comparison")
        replay = read(panel / "p13-catch.csv")
        require(len(replay) == len({(r["suite"], r["case"]) for r in replay}) == 26 and
                all(r["original"] == r["rust"] == "pass" for r in replay), "Catch2 regression")
        expected = dict(scope())
        require(len(calls) == 209 and {c["symbol"]: (c["phase"], c["module"]) for c in calls} == expected,
                "wrong symbol set")
        for phase, count in PHASES.items():
            subset = [r for r in results if r["phase"] == phase]
            keys = {(r["case"], int(r["line"])) for r in subset}
            cases = {key[0] for key in keys}
            require(len(subset) == len(keys) and len(cases) == {"p136": 15, "p137": 11, "p138": 6}[phase],
                    f"{phase} incomplete or duplicate")
            for c in calls:
                if c["phase"] == phase:
                    require(all(bool(c[language]) and set(c[language].split()) <= cases for language in LANGUAGES), c["symbol"])
            rows.append((arch, phase, count, len(cases), len(keys)))
        for kind in ("calls", "results"):
            digest = sha((panel / f"p13-final-{kind}.csv").read_bytes())
            require(fingerprints.setdefault(kind, digest) == digest, f"different {kind} across architectures")
    output.mkdir(exist_ok=True, parents=True)
    write(output / "p13-final.csv", "arch phase symbols cases observations", rows)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    for opt in ("work", "prefix", "extra", "rust", "compare", "output"):
        parser.add_argument("--" + opt, type=Path)
    parser.add_argument("--phase", choices=PHASES)
    cfg = parser.parse_args()
    if cfg.compare and cfg.output:
        reconcile(cfg.compare, cfg.output)
    elif cfg.work and cfg.prefix and cfg.extra and cfg.rust:
        panel(cfg)
    else:
        parser.error("specify a panel or a pair of reports")
