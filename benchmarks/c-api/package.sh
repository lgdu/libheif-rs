#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Installed products, isolated from both the C++ provider and the source tree.
set -euo pipefail
cd "$(dirname "$0")/../.."
export LC_ALL=C CARGO_PROFILE_DEV_DEBUG=0
unset LIBHEIF_PLUGIN_PATH
work=$(realpath -m "${C_API_WORK:-target/c-api}")
base="$work/packages"
src=$(realpath "${LIBHEIF_SOURCE:-target/libheif-bench/libheif-1.23.7}")
ref=$(realpath "${LIBHEIF_PREFIX:-target/libheif-bench/install}/lib")
extra=$(dirname "$(realpath "${LIBHEIF_EXTRA:-$work/extra/libheif/libheif.so.1}")")
args=(-DLIBHEIF_SOURCE="$src" -DCMAKE_INSTALL_LIBDIR=lib -DCARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}")
arch=$(uname -m)
mkdir -p "$base"
ulimit -c 0
table="$work/p13-presets.csv"
echo 'arch,preset,profile,library,ctest,modules,tools' > "$table"
# Compare common settings against the pinned source rather than a second
# hard-coded copy of the original preset list.
python3 - "$src" <<'PY'
import json
from pathlib import Path
import sys

def presets(root):
    items = json.loads((Path(root)/'CMakePresets.json').read_text())['configurePresets']
    result = {}
    for item in items:
        inherited = result.get(item.get('inherits'), {})
        result[item['name']] = dict(inherited, **item['cacheVariables'])
    return result

upstream, local = presets(sys.argv[1]), presets('.')
if set(upstream) != set(local) or len(local) != 5:
    raise ValueError('preset inventory')
for name, opts in local.items():
    for key, value in opts.items():
        if key in upstream[name] and value != upstream[name][key]:
            raise ValueError((name, key, value, upstream[name][key]))
PY
for name in release release-noplugins develop testing fuzzing; do
    build="$base/build-$name"
    prefix="$base/$name"
    opts=()
    # Test the superset of available tools with the plugin-enabled release.
    if [[ $name == release ]]; then opts+=(-DBUILD_DEVELOPMENT_TOOLS=ON); fi
    cmake --preset "$name" -B "$build" "${args[@]}" -DCMAKE_INSTALL_PREFIX="$prefix" "${opts[@]}"
    cmake --build "$build" --parallel "${JOBS:-4}"
    cmake --install "$build"
    profile=$(sed -n 's/^CMAKE_BUILD_TYPE:[^=]*=//p' "$build/CMakeCache.txt")
    tests=off
    if [[ $name == develop || $name == testing ]]; then
        ctest --test-dir "$build" --no-tests=error --output-on-failure
        tests=passed
    fi
    export PKG_CONFIG_PATH="$prefix/lib/pkgconfig:${PKG_CONFIG_PATH:-}"
    pkg-config --exact-version=1.23.7 libheif
    cc_args=(-std=c11 -Wall -Wextra -Werror benchmarks/c-api/package.c)
    modules=0
    if [[ $name == fuzzing ]]; then
        [[ ! -e $prefix/bin && -s $prefix/lib/libheif.a && ! -e $prefix/lib/libheif.so ]]
        read -ra flags <<<"$(pkg-config --static --libs --cflags libheif)"
        cc "${cc_args[@]}" "${flags[@]}" -o "$base/static"
        if ldd "$base/static" | grep 'libheif.so'; then exit 1; fi
        "$base/static" plugins disabled
        echo "$arch,$name,$profile,static,$tests,0,0" >> "$table"
        continue
    fi
    [[ $(readlink "$prefix/lib/libheif.so") == libheif.so.1 ]]
    readelf -d "$prefix/lib/libheif.so.1" | grep -F 'Library soname: [libheif.so.1]'
    read -ra flags <<<"$(pkg-config --libs --cflags libheif)"
    probe="$base/probe-$name"
    cc "${cc_args[@]}" "${flags[@]}" -Wl,-rpath,"$prefix/lib" -o "$probe"
    LD_LIBRARY_PATH="$ref:${LD_LIBRARY_PATH:-}" "$probe" plugins disabled
    if [[ $name == release ]]; then
        dir="$prefix/lib/libheif"
        [[ $(find "$dir" -type f -name '*.so' | wc -l) == 5 ]]
        "$probe" plugins "$dir"
        LD_LIBRARY_PATH="$extra:${LD_LIBRARY_PATH:-}" LIBHEIF_PLUGIN_PATH="$dir" "$probe" plugins "$dir"
        python3 benchmarks/c-api/package_cli.py --prefix "$prefix" --original "$ref" \
            --extra "$extra" --probe "$probe" --output "$work"
        python3 benchmarks/c-api/p217_commands.py --tools "$prefix/bin" --source "$src" \
            --original "$ref" --rust "$prefix/lib" --output "$work/p219"
        # An explicit decoder on the independent discovery build really
        # runs the external dav1d callbacks (including delayed output).
        # Loading the same ID in the release package keeps the graph-aware
        # builtin for layered images instead.
        for provider in discovery original; do
            path="$work/discovery"
            if [[ $provider == original ]]; then path="$ref"; fi
            LD_LIBRARY_PATH="$path:${LD_LIBRARY_PATH:-}" LIBHEIF_PLUGIN_PATH="$dir" \
                "$prefix/bin/heif-dec" --decoder dav1d "$work/aom-plugins/rust.avif" "$base/$provider.png"
        done
        cmp "$base/discovery.png" "$base/original.png"
        # Check the installed provider after automatic module discovery.
        # Reuse only the upstream observations from this exact C binary.
        if [[ ${REPLAY_PUBLIC:-false} == true ]]; then
            replay=$base/public
            mkdir -p "$replay"
            cp "$work"/{client,original-client.sha256,original.csv} "$replay"
            python3 benchmarks/c-api/compare.py --work "$replay" --original "$ref/libheif.so.1" \
                --rust "$prefix/lib/libheif.so.1" --reuse-original --check
            cmp "$replay/c-read.csv" "$work/c-read.csv"
            cp "$replay/c-read.csv" "$work/p13-installed.csv"
            python3 benchmarks/c-api/package_public.py --prefix "$prefix" --original "$ref" --work "$work"
        fi
        # Reconfigure only the packaging destination. Verify a staged install
        # with a separate compiled search path and runtime override.
        cmake -S . -B "$build" -DPLUGIN_INSTALL_DIRECTORY=lib/codec-overrides
        stage=$(mktemp -d "$base/stage.XXXXXXXX")
        DESTDIR="$stage" cmake --install "$build"
        staged="$stage$prefix"
        [[ ! -e $staged/lib/libheif && -L $staged/bin/heif-convert ]]
        "$staged/bin/heif-info" --version | grep -Fx "plugin path: $dir"
        LD_LIBRARY_PATH="$staged/lib:${LD_LIBRARY_PATH:-}" LIBHEIF_PLUGIN_PATH="$staged/lib/codec-overrides" \
            "$probe" plugins "$staged/lib/codec-overrides"
        # Reconfigure the same tree with just the two AV1 decoders.
        # Install into a clean staging root to catch stale install rules.
        cmake -S . -B "$build" -DWITH_EXAMPLES=OFF -DWITH_X265_PLUGIN=OFF \
            -DWITH_LIBDE265_PLUGIN=OFF -DWITH_AOM_ENCODER_PLUGIN=OFF
        cmake --build "$build" --parallel "${JOBS:-4}"
        subset=$(mktemp -d "$base/subset.XXXXXXXX")
        DESTDIR="$subset" cmake --install "$build"
        [[ ! -e $subset$prefix/bin ]]
        find "$subset$prefix/lib/codec-overrides" -type f -printf '%f\n' | sort | \
            diff -u <(printf '%s\n' libheif-aomdec.so libheif-dav1d.so) -
        modules=5
    else
        if [[ $name == develop ]]; then
            python3 benchmarks/c-api/package_cli.py --development --prefix "$prefix" --original "$ref" \
                --extra "$extra" --probe "$probe" --output "$work"
            # The development tools expose all metadata switches. Compare
            # the plugin-enabled libraries with the same executable each time.
            cc -std=c11 -O2 -Wall -Wextra -Werror -Wno-unused-function -Wno-deprecated-declarations \
                -I"$prefix/include" benchmarks/c-api/p24/reopen.c -L"$prefix/lib" \
                -Wl,-rpath-link,"$prefix/lib:${LD_LIBRARY_PATH:-}" -lheif -ldl -o "$base/reopen"
            mkdir -p "$work/p24"
            P24_REPORT="$work/p24" python3 benchmarks/c-api/p24/cli.py --tools "$prefix/bin" \
                --original "$extra" --rust "$base/release/lib" --author "$work/author" --reopen "$base/reopen"
        fi
        [[ ! -e $prefix/lib/libheif ]]
        LIBHEIF_PLUGIN_PATH="$base/release/lib/libheif" "$probe" plugins disabled
        "$prefix/bin/heif-info" --version | grep -Fx 'plugin path: plugins are disabled'
    fi
    tools=$(find "$prefix/bin" -type f -name 'heif-*' | wc -l)
    echo "$arch,$name,$profile,shared,$tests,$modules,$tools" >> "$table"
done
cat "$table"
