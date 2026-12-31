#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Optional Linux client-side call census. Run after native.sh clients and optional.

Record evaluated call expressions, including macro expansions, once per process.
This is supplementary reachability evidence. Keep the regular comparison run
unmodified. Do not infer coverage inside the library or through function pointers.
"""
from collections import defaultdict
import json
import os
from pathlib import Path
import shlex
import subprocess
from tempfile import TemporaryDirectory

from p134 import DOCS, check_calls, read, write

# Include the C declarations before defining function-like macros. Address-of
# expressions (e.g. dladdr checks) and the provider DSOs are unaffected.
PREAMBLE = r"""
#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif
#include <dlfcn.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/stat.h>
#include <libheif/heif.h>
#include <libheif/heif_items.h>
#include <libheif/heif_properties.h>
#include <libheif/heif_components.h>
#include <libheif/heif_entity_groups.h>
#include <libheif/heif_omaf.h>
#include <libheif/heif_plugin.h>
#include <libheif/heif_regions.h>
#include <libheif/heif_sequences.h>
#include <libheif/heif_tai_timestamps.h>
#include <libheif/heif_text.h>
#include <libheif/heif_tiling.h>
#include <libheif/heif_uncompressed.h>
static unsigned char p134_seen[P134_COUNT];
static inline void p134_mark(unsigned id) {
    __atomic_store_n(&p134_seen[id], 1, __ATOMIC_RELAXED);
}
__attribute__((destructor)) static void p134_save(void) {
    Dl_info info;
    struct stat actual, candidate;
    if (!dladdr((void*)heif_get_version, &info) || stat(info.dli_fname, &actual)) abort();
    const char* providers[] = {P134_BASE, P134_EXTRA, P134_RUST};
    unsigned lib = 0;
    while (lib < 3) {
        if (!stat(providers[lib], &candidate) && actual.st_ino == candidate.st_ino
            && actual.st_dev == candidate.st_dev) break;
        ++lib;
    }
    if (lib == 3) abort();
    FILE* f = fopen(P134_LOG, "a");
    if (!f) abort();
    for (unsigned i = 0; i < P134_COUNT; ++i) {
        if (__atomic_load_n(&p134_seen[i], __ATOMIC_RELAXED))
            fprintf(f, "%u %u %s\n", lib, i, P134_CLIENT);
    }
    if (fclose(f)) abort();
}
"""


def header(directory, names, libraries):
    definitions = {"P134_LOG": directory / "reached.log", **libraries}
    lines = [f"#define {k} {json.dumps(str(v))}" for k, v in definitions.items()]
    lines += [f"#define P134_COUNT {len(names)}", PREAMBLE]
    for i, name in enumerate(names):
        # stream.c substitutes its own input and decode functions for client.c.
        special = name in ("heif_context_read_from_memory_without_copy", "heif_decode_image")
        if special:
            lines.append("#ifndef P134_STREAM")
        lines.append(f"#define {name}(...) (p134_mark({i}), {name}(__VA_ARGS__))")
        if special:
            lines.append("#endif")
    (directory / "calls.h").write_text("\n".join(lines) + "\n")


def driver(directory, compiler):
    # Scope the extra include to this project's executable comparison clients.
    # Leave the ABI probe, plugin DSOs and discovery's independently built
    # fourth library out of this three-provider census. Both lifecycle
    # executables also use that fourth library and count unloads through
    # process exit. The census destructor cannot identify this provider.
    path = directory / compiler
    compiler = shlex.quote(os.environ.get(compiler, "cc" if compiler == "CC" else "c++"))
    path.write_text(f"""#!/usr/bin/env bash
set -eu
case " $* " in
  *" -shared "*|*benchmarks/c-api/discovery.c*|*benchmarks/c-api/p193_plugins.c*|*benchmarks/c-api/p235/reload.c*) ;;
  *benchmarks/c-api/*)
    for ((i=1; i<$#; i++)); do
        if [[ ${{!i}} == -o ]]; then
            j=$((i+1))
            client=${{!j}}
            client=${{client#"$C_API_WORK"/}}
            if [[ $client == stream ]]; then set -- -DP134_STREAM "$@"; fi
            set -- -include "$(dirname "$0")/calls.h" "-DP134_CLIENT=\\"$client\\"" "$@"
            break
        fi
    done ;;
esac
exec {compiler} "$@"
""")
    path.chmod(0o755)
    return str(path)


def client_name(path):
    # relation_cases.py rebuilds two clients in a random temporary directory.
    # Identify these distinct runs by their suite and executable, on both sides.
    parent, _, name = path.partition("/")
    if parent.startswith("tmp") and name in {"relations", "consumer"}:
        return "relation_cases/" + name
    return path


def validate_direct(functions, calls):
    """Every function must be reached from a common executable on both sides."""
    if len(set(functions)) != 465 or len(functions) != 465:
        raise ValueError("expected 465 distinct function names")
    base, extra, rust = calls
    for name in functions:
        if not (base[name] | extra[name]) & rust[name]:
            raise ValueError(f"No shared calling client for {name}")


def main():
    names = [row["symbol"] for row in read(DOCS / "p134-imports.csv")]
    # Keep the historical 369-symbol table stable. Record the remaining
    # direct function calls separately. heif_error_success is a data object.
    functions = [r["name"] for r in read(DOCS / "c-abi-rust.csv") if r["elf_type"] == "FUNC"]
    if len(functions) != 465 or not set(names) <= set(functions):
        raise ValueError("unexpected ABI inventory")
    work = Path(os.getenv("C_API_WORK", "target/c-api")).resolve()
    src = Path("target/libheif-bench/install").resolve()
    extra = Path(os.getenv("LIBHEIF_EXTRA", work / "extra/libheif/libheif.so.1")).absolute()
    de = Path(os.getenv("DE265_PREFIX", work / "de265")).resolve()
    if not extra.is_file():
        raise SystemExit("Run native.sh optional first")
    with TemporaryDirectory(prefix="calls-", dir=work) as temp:
        folder = Path(temp)
        libraries = {"P134_BASE": src / "lib/libheif.so.1", "P134_EXTRA": extra,
                     "P134_RUST": folder / "rust/libheif.so.1"}
        header(folder, functions, libraries)
        env = dict(os.environ, CC=driver(folder, "CC"), CXX=driver(folder, "CXX"),
                   C_API_WORK=temp, LIBHEIF_PREFIX=str(src), LIBHEIF_EXTRA=str(extra), DE265_PREFIX=str(de))
        for k, d in (("PKG_CONFIG_PATH", "lib/pkgconfig"), ("LIBRARY_PATH", "lib"), ("LD_LIBRARY_PATH", "lib")):
            env[k] = str(de / d) + (":" + env[k] if env.get(k) else "")
        for script in (["check.sh"], ["native.sh", "optional"]):
            subprocess.run(["bash", "benchmarks/c-api/" + script[0], *script[1:]], env=env, check=True)
        calls = [defaultdict(set) for _ in libraries]
        for line in (folder / "reached.log").read_text().splitlines():
            provider, index, client = line.split()
            calls[int(provider)][functions[int(index)]].add(client_name(client))
        write(work / "p134-calls.csv", "symbol upstream upstream_optional rust",
              [(n, *(" ".join(sorted(c[n])) for c in calls)) for n in names])
        validate_direct(functions, calls)
        (work / "p219").mkdir(exist_ok=True)
        write(work / "p219/direct.csv", "symbol upstream upstream_optional rust",
              [(n, *(" ".join(sorted(c[n])) for c in calls)) for n in functions])
        print(f"Compared {len(functions)} functions including {check_calls(work)}/{len(names)} P13.4 entries")


if __name__ == "__main__":
    main()
