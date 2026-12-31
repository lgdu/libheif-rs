#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
set -euo pipefail
headers=${1:?headers}
provider=${2:?library}
discovery=${3:?automatic discovery}
root=${4:?reports}
side=${5:?provider name}
mkdir -p "$root"
work=$(mktemp -d "$root/epoch.XXXXXXXX")
work=$(cd "$work" && pwd)
trap 'rm -rf -- "$work"' EXIT
dir=$(dirname "$provider")
mkdir "$work/new" "$work/live path"
cc=("${CC:-cc}" -std=c11 -O2 -Wall -Wextra -Werror -pthread -I"$headers")
src=benchmarks/c-api/p235/reload.c
extension=so
runner=(./reload)
case "$(uname -s)" in
  Darwin)
    module=(-dynamiclib -Wl,-undefined,dynamic_lookup)
    link=(-Wl,-export_dynamic "$provider" "-Wl,-rpath,$dir")
    export DYLD_LIBRARY_PATH="$dir"
    ;;
  MINGW*|MSYS*)
    extension=dll
    runner=(/usr/bin/timeout --kill-after=5s 45s ./reload)
    module=(-shared)
    link=("$provider")
    export PATH="$dir:$PATH"
    ;;
  Linux)
    module=(-fPIC -shared)
    link=(-Wl,--export-dynamic "$provider" -ldl -Wl,-rpath-link,"$dir:${LD_LIBRARY_PATH:-}")
    export LD_LIBRARY_PATH="$dir${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
    ;;
  *) exit 2 ;;
esac
for n in 1 2; do
    "${cc[@]}" -DBUILD=$n "$src" "${module[@]}" -o "$work/$n.$extension"
done
"${cc[@]}" "$src" "${link[@]}" -o "$work/reload"
reference=0
if [[ $side == upstream ]];then reference=1;fi
mkdir "$work/empty"
(
    cd "$work"
    echo 'provider,discovery,method,iteration,mode,build,guard,mapped_before_retire,cleanup_before_retire,init,cleanup,created,destroyed,reads,still_loaded,events'
    dir="$PWD/live path"
    empty="$PWD/empty"
    if [[ $extension == dll ]];then
        dir=$(cygpath -m "$dir")
        empty=$(cygpath -m "$empty")
    fi
    for method in 0 1 2 3; do
        if [[ $method == 2 && $discovery == 0 ]];then continue;fi
        first=(0)
        if [[ $method == 3 && $reference == 1 ]];then
            # A repeated dlopen can keep the reference module resident.
            # Isolate these trials so every one starts from an empty loader.
            first=({0..8})
        fi
        for start in "${first[@]}"; do
            for i in {0..8}; do
                cp "$((1+i%2)).$extension" "new/$i.$extension"
            done
            export LIBHEIF_PLUGIN_PATH="$empty"
            if [[ $method -ge 2 ]]; then export LIBHEIF_PLUGIN_PATH="$dir";fi
            echo "Plugin reload $side discovery=$discovery method=$method start=$start" >&2
            MSYS2_ARG_CONV_EXCL='*' "${runner[@]}" "$discovery" "$reference" "$dir" "$dir/p235-live.$extension" \
              new/{0..8}."$extension" "$method" "$start"
        done
    done
) | tr -d '\r' > "$root/p235-reload-$side-$discovery.csv"
test "$(wc -l <"$root/p235-reload-$side-$discovery.csv")" -eq $((14+discovery*2))
tail -1 "$root/p235-reload-$side-$discovery.csv"
