# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare a delayed sequence decoder against libheif 1.23.7 on both writers' files."""
import argparse
import csv
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

from p135 import switch_codec


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def timeline(fmt, layout, mode, reader):
    base = 40 if fmt == "heic" else 160
    y = [base, (200 - base if layout == "mixed" else base) + 1, base + 2]
    ids = [0, 1, 2] * 2
    if mode == "reorder" and layout == "single":
        ids = [1, 0, 2] * 2
    if mode == "skip" and reader == "original":
        # The upstream input cursor does not move on a raw read. Rust keeps
        # data, metadata and duration aligned on the next unconsumed frame.
        ids = [0, None, 1, 2, 0, 1]
    labels = [f"{y[i]}.{40 + k % 3}.F{i}" if i is not None else "" for k, i in enumerate(ids)]
    if mode == "skip":
        labels[1] = "skip.41"
    if mode == "once":
        labels = labels[:3]
    if mode == "resume":
        labels.insert(3, "pause")
    if mode in ("empty", "v4", "push-error", "poll-error"):
        labels = []
    if mode == "fallback":
        labels = [f"{y[i]}.{40 + i}.F0" for i in ids]
    if mode == "flush-error":
        labels = labels[:5] if layout == "single" else []
    return " ".join(labels)


def compare(run, writer, fmt, layout, path, mode):
    observations = []
    for reader in ("original", "rust"):
        row = run(reader, mode, path).strip().split(",")
        expected = timeline(fmt, layout, mode, reader)
        context = f"{writer}/{fmt}/{layout}/{mode}/{reader}: {row}"
        require(len(row) == 9 and row[0].strip() == expected, context)
        require(int(row[1]) == expected.count(".F"), context)
        error = "7/0" if mode == "empty" or mode.endswith("-error") else "13/0"
        if mode == "v4":
            error = "11/6003"
        if layout == "budget":
            error = "2/1000"
            require(row[4] == "32" and row[6] == "0", context)
        require(row[2] == error and row[3] == row[7], context)
        observations.append([row[0].strip(), *row[1:]])
    same = observations[0] == observations[1]
    require(same == (mode != "skip"), f"{context} vs {observations[0]}")
    return [writer, fmt, layout, mode, "exact" if same else "raw-resync",
            *observations[0], *observations[1]]


def exercise(args, tmp):
    client = tmp / "client"
    loader = os.environ.get("LD_LIBRARY_PATH", "")
    subprocess.run(["cc", "-std=c11", "-Wall", "-Wextra", "-O2", f"-I{args.prefix}/include",
                    Path(__file__).with_suffix(".c"), f"-L{args.prefix}/lib", "-lheif", "-ldl",
                    f"-Wl,-rpath-link,{args.prefix}/lib:{loader}", "-o", client], check=True)
    providers = {"original": args.original.resolve(strict=True), "rust": args.rust.resolve(strict=True)}
    for name, library in providers.items():
        (tmp / name).mkdir()
        (tmp / name / "libheif.so.1").symlink_to(library)

    def run(name, *params):
        env = dict(os.environ, LD_LIBRARY_PATH=f"{tmp / name}:{loader}")
        return subprocess.check_output([client, providers[name], *params], text=True, env=env, timeout=60)

    rows = []
    for writer in providers:
        files = {}
        for fmt in ("avif", "heic"):
            path = tmp / f"{fmt}.mp4"
            run(writer, "write", path, fmt, "3", "2")
            files[fmt] = path.read_bytes()
        for fmt, data in files.items():
            other = files["heic" if fmt == "avif" else "avif"]
            path = tmp / "test.mp4"
            for layout, content in (("single", data), ("switch", switch_codec(data, data, False)),
                                    ("mixed", switch_codec(data, other, False))):
                path.write_bytes(content)
                for mode in ("immediate", "delayed", "drain", "empty", "flush-error", "reorder",
                             "once", "resume", "v5", "skip"):
                    rows.append(compare(run, writer, fmt, layout, path, mode))
                if layout == "mixed":
                    # Rust-only checks outside the upstream callback comparisons.
                    native = run("rust", "builtin", path)
                    auto = run("rust", "auto", path, fmt)
                    explicit = run("rust", "partial", path, fmt)
                    require(auto == native and ",6,13/0,0," in auto, f"{writer}/{fmt} partial fallback: {auto}")
                    require(explicit.startswith(",0,11/0,0,"), f"{writer}/{fmt} partial override: {explicit}")
            path.write_bytes(data)
            for mode in ("v4", "fallback", "push-error", "poll-error"):
                rows.append(compare(run, writer, fmt, "single", path, mode))
            run(writer, "write-alpha", path, fmt, "3", "2")
            rows.append(compare(run, writer, fmt, "paired", path, "alpha"))
            run(writer, "write", path, fmt, "3", "12")
            rows.append(compare(run, writer, fmt, "budget", path, "empty"))
    return rows


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    for key in ("prefix", "original", "rust", "output"):
        ap.add_argument("--" + key, type=Path, required=True)
    args = ap.parse_args()
    with TemporaryDirectory() as tmp:
        rows = exercise(args, Path(tmp))
    args.output.parent.mkdir(parents=True, exist_ok=True)
    fields = ("timeline", "images", "end", "opened", "pushed", "polls", "flushes", "freed", "packet_hash")
    with args.output.open("w", newline="") as dst:
        out = csv.writer(dst, lineterminator="\n")
        out.writerow(["writer", "format", "layout", "mode", "result",
                      *(f"{lib}_{key}" for lib in ("original", "rust") for key in fields)])
        out.writerows(rows)
    print(f"Plugin decode: {len(rows)} comparisons, {sum(row[4] == 'exact' for row in rows)} exact, "
          f"{sum(row[4] == 'raw-resync' for row in rows)} raw-resync")


if __name__ == "__main__":
    main()
