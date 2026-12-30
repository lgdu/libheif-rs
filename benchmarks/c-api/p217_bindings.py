#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Reuse the upstream headers, Go source and post.js staged by native.sh clients."""

import argparse
import csv
import os
import re
import shutil
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
CODECS = ("heic", "avif")


def require(ok, detail):
    if not ok:
        raise ValueError(detail)


def run(command, directory, env, prefix=None):
    result = subprocess.run(
        command, cwd=directory, env=env, text=True, timeout=180, stdout=subprocess.PIPE
    )
    if result.returncode:
        raise RuntimeError(f"{command[0]} exited with {result.returncode}\n{result.stdout[-2000:]}")
    if prefix:
        return [
            line.split(",")[1:] for line in result.stdout.splitlines() if line.startswith(prefix + ",")
        ]


def build(work, prefix):
    native = work / "p217-async"
    go = work / "go-tests/go/heif"
    race = work / "go-lifetime"
    node = work / "node-tests"
    shutil.copyfile(ROOT / "bindings/go/lifetime_test.go", go / "lifetime_test.go")
    shutil.copyfile(ROOT / "bindings/node/lifetime.js", node / "lifetime.js")
    env = dict(
        os.environ,
        GO111MODULE="off",
        GOPATH=str(work / "go-tests"),
        CGO_ENABLED="1",
        HEIF_TEST_RELATIONS=str(work / "go-tests/mixed.avif"),
    )
    env["PKG_CONFIG_PATH"] = os.pathsep.join(
        filter(None, (str(prefix / "lib/pkgconfig"), env.get("PKG_CONFIG_PATH")))
    )
    run(["go", "test", "-race", "-c", "-o", race], go, env)
    run(
        [
            os.getenv("CXX", "c++"),
            "-std=c++17",
            "-Wall",
            "-Wextra",
            "-Werror",
            "-pthread",
            "-isystem",
            prefix / "include",
            ROOT / "benchmarks/c-api/p217_async.cc",
            f"-L{prefix}/lib",
            "-lheif",
            "-o",
            native,
        ],
        work,
        env,
    )

    def collect(lib):
        local = dict(env, LD_BIND_NOW="1")
        local["LD_LIBRARY_PATH"] = os.pathsep.join(filter(None, (str(lib), env.get("LD_LIBRARY_PATH"))))
        return (
            run([native, "1.heif", "4.heif"], node, local, "cpp"),
            run([race, "-test.v", "-test.run", "^TestConcurrentReleases$"], go, local, "lifetime"),
            run(["node", "--expose-gc", "lifetime.js", lib.name], node, local, "lifetime"),
        )

    return collect(prefix / "lib"), collect(work / "rust")


def validate(original, candidate):
    (cpp, go, node), (rust, go2, node2) = original, candidate
    require(len(cpp) == len(rust) == 14, "missing C++ case")
    cases = ("ok", "read", "seek", "timeout", "eof", "rebind", "recover")
    normal = {}
    for j, (ref, got) in enumerate(zip(cpp, rust, strict=True)):
        expected = [str(j // 7), cases[j % 7]]
        require(ref[:2] == got[:2] == expected, (ref, got))
        idx, case = expected
        if case in ("read", "seek", "timeout", "eof"):
            status = "2/100" if case in ("read", "seek") else "2/0"
            require(ref[2:] == got[2:] == ["open", status, "-", "1"], (ref, got))
        else:
            for item in (ref, got):
                require(
                    item[2:4] == ["done", "0/0"]
                    and item[-1] == "0"
                    and re.fullmatch(r"64x64-[0-9a-f]{1,16}", item[4]),
                    item,
                )
            if case == "ok":
                normal[idx] = ref[4]
            require(got[4] == normal[idx], ("stale Rust pixels", got))
            if case == "rebind":
                require(ref[4] in (normal[idx], cpp[(1 - int(idx)) * len(cases)][4]), ref)
            else:
                require(ref == got, (ref, got))
        yield [
            "cpp",
            CODECS[int(idx)],
            case,
            ref[2] + "/" + ref[3],
            got[2] + "/" + got[3],
            ref[4],
            got[4],
        ]
    require(len(set(normal.values())) == 2, "fixture pixels are indistinguishable")
    require(go == go2 and len(go) == 1 and go[0][:3] == ["4", "12", "12"], (go, go2))
    for case, value in zip(("primary", "depth", "thumbnail"), go[0][3:], strict=True):
        require(re.fullmatch("[0-9a-f]{64}", value), value)
        yield ["go", "avif", case, "ok", "ok", value, value]
    require(len(node) == len(node2) == 4, "missing JS callback case")
    hashes = {}
    for j, (ref, got) in enumerate(zip(node, node2, strict=True)):
        idx = j % 2
        case = "held" if j < 2 else "early"
        require(ref[:3] == got[:3] == [str(idx), case, "1"] and ref[3:5] == got[3:5], (ref, got))
        require(len(ref) == 7 and got[5:] == ["ok", "ok"], (ref, got))
        for i, checksum in ((idx, ref[3]), (1 - idx, ref[4])):
            require(
                re.fullmatch("[0-9a-f]{64}", checksum) and hashes.setdefault(i, checksum) == checksum,
                "JS changed pixels",
            )
        require(all(s == "ok" or (case == "early" and s == "6/1000") for s in ref[5:]), ref)
        yield ["node", CODECS[idx], case, "+".join(ref[5:]), "+".join(got[5:]), ref[3], got[3]]
    require(len(set(hashes.values())) == 2, "JS fixtures should be distinct")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--work", type=Path, required=True)
    parser.add_argument("--prefix", type=Path, required=True)
    args = parser.parse_args()
    work = args.work.resolve()
    rows = list(validate(*build(work, args.prefix.resolve())))
    out = work / "p219"
    out.mkdir(exist_ok=True)
    with (out / "bindings.csv").open("w", newline="") as f:
        writer = csv.writer(f, lineterminator="\n")
        writer.writerow("client codec case reference rust reference_pixels rust_pixels".split())
        writer.writerows(rows)
    print(f"{len(rows)} C++/Go/Node checks")


if __name__ == "__main__":
    main()
