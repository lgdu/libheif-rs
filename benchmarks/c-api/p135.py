# SPDX-License-Identifier: LGPL-3.0-or-later
"""Exercise the fixed P13.5 cohort against both DSOs, then reconcile Linux panels."""
import argparse
from collections import defaultdict
import csv
import difflib
import hashlib
import os
from pathlib import Path
import struct
import subprocess
from tempfile import TemporaryDirectory
from types import SimpleNamespace

from author import run
from compare import TARGET, cases, require
from p134 import write
from p134_calls import header
from p134_tracks import box, boxes, word
from release_report import ARCHES, DOCS, read

SCOPE = "66686964c6e6eda7eb1c8bcce48de0152e43badaa37439b8178b00ded15f6667"
DIRECT = ("components", "sensors", "samples", "edges", "changes")
LANGUAGES = ("c", "cxx")
FORMATS = ("heic", "avif")
PROVIDERS = ("upstream", "rust")
TRUNCATED = ("heic.fyi", "broken-truncated.heic")


def sha(data):
    return hashlib.sha256(data).hexdigest()


def cohort():
    with (DOCS.parent / "tools/compatibility/p134.tsv").open() as f:
        partial = {r["条目"] for r in csv.DictReader(f, delimiter="\t") if r["验证状态"] == "局部验证"}
    names = {r["条目"]: r["模块"] for r in read(DOCS / "compatibility/api.csv")
             if r["条目"] in partial and r["模块"] in {"sequences", "components", "properties"}}
    require(len(names) == 123 and sha("\n".join(sorted(names)).encode()) == SCOPE, "changed cohort")
    return dict(sorted(names.items()))


def clients(d, prefix, trace=False):
    source = Path(__file__).with_suffix(".c")
    result = {}
    for lang, compiler, flags in (("c", os.getenv("CC", "cc"), ["-std=c11"]),
                                  ("cxx", os.getenv("CXX", "c++"), ["-std=c++17", "-x", "c++"])):
        exe = d / (lang + ("-trace" if trace else ""))
        if trace:
            flags.extend(["-include", str(d / "calls.h"), f'-DP134_CLIENT="{lang}"'])
        subprocess.run([compiler, *flags, "-O2", "-Wall", "-Wextra", "-Werror", "-Wno-unused-function",
                        "-fPIC", f"-I{prefix}/include", source, f"-L{prefix}/lib", "-lheif", "-ldl", "-o", exe],
                       check=True)
        result[lang] = exe
    return result


def alternate_entry(src):
    """Select stsd[1] for the first chunk. The first-entry accessors still describe stsd[0]."""
    uri = b"urn:example:libheif:fixture"
    seen = []

    def change(kind, data):
        if kind in (b"trak", b"mdia", b"minf", b"stbl") and uri in data:
            data = b"".join(change(k, v) for k, v in boxes(data))
        elif kind == b"stsd":
            require(data[4:8] == word(1), "unexpected stsd")
            data = data[:4] + word(2) + data[8:] + data[8:].replace(uri, b"urn:changed:libheif:fixture")
            seen.append(kind)
        elif kind == b"stsc":
            require(data[16:20] == word(1), "unexpected stsc")
            data = data[:16] + word(2) + data[20:]
            seen.append(kind)
        return box(kind, data)

    prefix = bytearray()
    movie = b""
    for kind, data in boxes(src):
        if kind == b"moov":
            movie = b"".join(change(k, v) for k, v in boxes(data))
            prefix.extend(box(b"free", bytes(len(data))))
        else:
            prefix.extend(box(kind, data))
    require(sorted(seen) == [b"stsc", b"stsd"], "no multi-entry metadata track")
    return prefix + box(b"moov", movie)


def switch_codec(src, other, append_only):
    """Replace frame 1 by a sync sample from the opposite codec. Keep the cover and both URI tracks."""
    def tables(data):
        for key in (b"moov", b"trak", b"mdia", b"minf", b"stbl"):
            data = next(v for k, v in boxes(data) if k == key and (key != b"trak" or b"pict" in v))
        return dict(boxes(data))

    def numbers(values):
        return b"".join(word(v) for v in values)

    def offsets(data):
        sizes = list(struct.unpack(">3I", data[b"stsz"][12:]))
        view = data[b"stco"][8:]
        require(len(view) in (4, 12) and all(sizes), "expected three sync frames")
        if len(view) == 4:
            start = int.from_bytes(view, "big")
            return [start, start + sizes[0], start + sizes[0] + sizes[1]], sizes
        return list(struct.unpack(">3I", view)), sizes

    one, two = tables(src), tables(other)
    pos, lengths = offsets(one)
    src_pos, src_lengths = offsets(two)
    replacement = other[src_pos[0]:src_pos[0] + src_lengths[0]]
    lengths[1] = len(replacement)
    if append_only:
        # Logical order 0,1,2 with physical order 0,2,1 across two mdats.
        pos[1] = len(src) + 8
        payloads = [replacement]
    else:
        payloads = [src[pos[0]:pos[0] + lengths[0]], replacement, src[pos[2]:pos[2] + lengths[2]]]
        pos[0] = len(src) + 8
        pos[1] = pos[0] + lengths[0]
        pos[2] = pos[1] + lengths[1]
    changed = {
        b"stsd": numbers([0, 2]) + one[b"stsd"][8:] + two[b"stsd"][8:],
        b"stsc": numbers([0, 3, 1, 1, 1, 2, 1, 2, 3, 1, 1]),
        b"stsz": numbers([0, 0, 3, *lengths]),
        b"stco": numbers([0, 3, *pos]),
    }

    def convert(kind, data):
        if kind == b"trak" and b"pict" not in data:
            return box(kind, data)
        if kind in (b"trak", b"mdia", b"minf", b"stbl"):
            data = b"".join(convert(k, v) for k, v in boxes(data))
        return box(kind, changed.get(kind, data))

    body = bytearray()
    movie = None
    for k, v in boxes(src):
        if k == b"moov":
            movie = b"".join(convert(*p) for p in boxes(v))
            body += box(b"free", bytes(len(v)))
        else:
            body += box(k, v)
    require(movie, "missing movie")
    return body + box(b"mdat", b"".join(payloads)) + box(b"moov", movie)


def check_file(mode, text):
    if mode == 3:
        require(text == "read 4/3007\n", "unknown essential property accepted")
    elif mode < 3:
        expected = ("text-4 1 [zh-CN]", "properties 1 138 138 0", "transform-count 3 3")
        require(expected[mode] in text, "missing property observations")
    else:
        n = 6 if mode in (5, 11) else 3
        require(text.count("frame-") == n and text.count("packet-") == n * 2 and
                text.count(f" {n} 13/0\n") == 3 and "[urn:example:libheif:fixture]" in text, "movie read")


def exercise(d, programs, libraries, traced=None):
    # Compare both languages and providers reading each *same* file.
    # Encoder output is not required to be bit-exact between providers or hosts.
    observed = {}

    def test(lang, provider, label, *args):
        exe, lib = programs[lang], libraries[provider]
        text = run(exe, lib, *args).decode()
        if traced is not None:
            log = d / "reached.log"
            for line in log.read_text().splitlines():
                owner, slot, client = line.split()
                require(owner == str(PROVIDERS.index(provider) + 1) and client == lang, "wrong DSO")
                traced[int(slot), lang, provider].add(label)
            log.write_text("")
        else:
            expected = observed.setdefault(label, text)
            diff = difflib.unified_diff(expected.splitlines(), text.splitlines(), lineterm="")
            require(expected == text and text, f"{label} {lang} {provider}\n" + "\n".join(diff))
        return text

    for lang in programs:
        for provider in libraries:
            for case in DIRECT:
                test(lang, provider, case, case)
            for fmt in FORMATS:
                for mode in range(7):
                    name = f"{fmt}-{mode}"
                    path = d / f"{name}-{provider}-{lang}"
                    out = test(lang, provider, f"write-{name}", "write", path, str(mode), str(FORMATS.index(fmt)))
                    require(f"cover {4 if mode >= 4 else 1}\n" in out, "wrong item id")

    # Read every file with both providers and both languages.
    for lang in programs:
        for provider in libraries:
            for fmt in FORMATS:
                for mode in range(12):
                    for writer in PROVIDERS:
                        for origin in LANGUAGES:
                            path = d / f"{fmt}-{mode}-{writer}-{origin}"
                            if mode == 7:
                                src = d / f"{fmt}-6-{writer}-{origin}"
                                path.write_bytes(alternate_entry(src.read_bytes()))
                            elif mode in (8, 9):
                                src = d / f"{fmt}-6-{writer}-{origin}"
                                alt = d / f"{'avif' if fmt == 'heic' else 'heic'}-6-{writer}-{origin}"
                                path.write_bytes(switch_codec(src.read_bytes(), alt.read_bytes(), mode == 9))
                            elif mode >= 10:
                                path = d / f"{fmt}-{6 if mode == 10 else 5}-{writer}-{origin}"
                            label = f"read-{fmt}-{mode}-{writer}-{origin}"
                            text = test(lang, provider, label, "read", path, str(mode))
                            check_file(mode, text)
    return observed


def check_public(programs, upstream, rust):
    args = SimpleNamespace(heic=TARGET / "heic-public/data", avif=TARGET / "avif-iso/official")
    for group, src, name, path, digest in cases(args):
        require(sha(path.read_bytes()) == digest, name)
        pair = None
        for lang, exe in programs.items():
            results = tuple(run(exe, lib, "read", path, "-1") for lib in (upstream, rust))
            require(pair is None or results == pair, f"{lang} public: {src}/{name}")
            pair = results
        a, b = pair
        if (src, name) == TRUNCATED:
            require(b"tracks 0 0 0 0" in a and b == b"read 2/100\n", "changed truncation handling")
            result = "earlier-rejection"
        else:
            require(a == b and a, f"public header: {src}/{name}\n{a!r}\n{b!r}")
            result = "equal"
        yield group, src, name, digest, result, sha(a), sha(b)


def panel(args):
    upstream = args.prefix / "lib/libheif.so.1"
    libs = {"upstream": args.extra, "rust": args.rust}
    names = cohort()
    with TemporaryDirectory(dir=args.work) as tmp:
        d = Path(tmp)
        programs = clients(d, args.prefix)
        observed = exercise(d, programs, libs)
        write(args.work / "p135-observations.csv", "case line value",
              ((key, i, value) for key, body in observed.items() for i, value in enumerate(body.splitlines())))
        header(d, list(names), {"P134_BASE": upstream, "P134_EXTRA": args.extra, "P134_RUST": args.rust})
        (d / "reached.log").write_text("")
        traced = defaultdict(set)
        exercise(d, clients(d, args.prefix, True), libs, traced)
        calls = []
        for i, (name, module) in enumerate(names.items()):
            common = []
            for lang in LANGUAGES:
                labels = traced[i, lang, "upstream"]
                require(labels and labels == traced[i, lang, "rust"], f"call mismatch: {lang} {name}")
                common.append(" ".join(sorted(labels)))
            calls.append((module, name, *common))
        write(args.work / "p135-calls.csv", "module symbol c cxx", calls)
        write(args.work / "p135-public.csv", "set source path sha256 result upstream rust",
              check_public(programs, upstream, args.rust))
    print(verify(args.work))


def verify(folder):
    calls = read(folder / "p135-calls.csv")
    public = read(folder / "p135-public.csv")
    values = read(folder / "p135-observations.csv")
    require([(r["symbol"], r["module"]) for r in calls] == list(cohort().items()), "wrong call set")
    observed = defaultdict(list)
    for row in values:
        group = observed[row["case"]]
        require(int(row["line"]) == len(group) and row["value"], "missing observation")
        group.append(row["value"])
    labels = set(DIRECT)
    for fmt in FORMATS:
        labels.update(f"write-{fmt}-{mode}" for mode in range(7))
        for writer in PROVIDERS:
            for origin in LANGUAGES:
                for mode in range(12):
                    key = f"read-{fmt}-{mode}-{writer}-{origin}"
                    labels.add(key)
                    check_file(mode, "\n".join(observed[key]) + "\n")
                    if mode in (8, 9):
                        # Prove the decoder actually switched and switched back,
                        # even if the two providers were to fail identically.
                        def pixels(codec, index, which):
                            lines = observed[f"read-{codec}-{which}-{writer}-{origin}"]
                            return next(x.split()[2] for x in lines if x.startswith(f"frame-1-{index} "))
                        other = "avif" if fmt == "heic" else "heic"
                        require([pixels(fmt, i, mode) for i in range(3)] ==
                                [pixels(fmt, 0, 6), pixels(other, 0, 6), pixels(fmt, 2, 6)], key)
    require(observed.keys() == labels and len(values) == 3181, "unexpected panel size")
    for r in calls:
        require(all(set(r[k].split()) <= labels and r[k] for k in LANGUAGES), r["symbol"])
    expected = [(g, s, n, digest) for g, s, n, _, digest in cases(SimpleNamespace(heic=TARGET, avif=TARGET))]
    require([(r["set"], r["source"], r["path"], r["sha256"]) for r in public] == expected,
            "missing or duplicate sample")
    for r in public:
        known = (r["source"], r["path"]) == TRUNCATED
        require((r["upstream"] != r["rust"]) == known and len(r["upstream"]) == len(r["rust"]) == 64 and
                r["result"] == ("earlier-rejection" if known else "equal"), r["path"])
    return (len(calls), len(observed), len(values), sum(r["value"].startswith("frame-") for r in values),
            sum(r["value"].startswith("packet-") for r in values), len(public),
            sum(r["result"] == "equal" for r in public))


def compare(root, out):
    out.mkdir(parents=True, exist_ok=True)
    rows = []
    for arch in ARCHES:
        folder = root / f"reports-{arch}"
        rows.append((arch, *verify(folder)))
        for name in ("p135-calls.csv", "p135-public.csv"):
            require((folder / name).read_bytes() == (root / f"reports-{ARCHES[0]}" / name).read_bytes(), name)
    write(out / "p13-interfaces.csv", "arch symbols cases observations frames packets samples equal_headers", rows)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for option in ("work", "prefix", "extra", "rust", "compare", "output"):
        parser.add_argument("--" + option, type=Path)
    args = parser.parse_args()
    if args.compare and args.output:
        compare(args.compare, args.output)
    elif args.work and args.prefix and args.extra and args.rust:
        panel(args)
    else:
        parser.error("use --compare and --output, or --work, --prefix, --extra, --rust")
