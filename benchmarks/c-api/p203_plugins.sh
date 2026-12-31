#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Exercise a specific C provider without relying on an installed system libheif.
set -euo pipefail
include=${1:?public headers}
provider=${2:?absolute provider path}
discovery=${3:?0 or 1}
root=${4:?work directory}
mkdir -p "$root"
bash benchmarks/c-api/p235/reload.sh "$include" "$provider" "$discovery" "$root" rust
work=$(mktemp -d "$root/p203.XXXXXXXX")
work=$(cd "$work" && pwd)
dir=$(dirname "$provider")
a="$work/path a"
b="$work/path b"
mkdir "$a" "$b"
cc=("${CC:-cc}" -std=c11 -O2 -Wall -Wextra -Werror -pthread -I"$include")
source=benchmarks/c-api/p193_plugins.c
separator=:
program="$work/registry"
case $(uname -s) in
  Darwin)
    ext=dylib
    module=(-dynamiclib -Wl,-undefined,dynamic_lookup)
    link=(-Wl,-export_dynamic "$provider" "-Wl,-rpath,$dir")
    export DYLD_LIBRARY_PATH="$dir"
    ;;
  MINGW*|MSYS*)
    ext=dll
    program+=.exe
    module=(-shared "$provider")
    link=("$provider")
    export PATH="$dir:$PATH"
    separator=';'
    ;;
  Linux)
    ext=so
    module=(-fPIC -shared)
    link=(-Wl,--export-dynamic "$provider" -ldl)
    export LD_LIBRARY_PATH="$dir${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
    ;;
  *) exit 2 ;;
esac
"${cc[@]}" -DMODULE=0 "$source" "${module[@]}" -o "$a/p193-a.$ext"
"${cc[@]}" -DMODULE=1 "$source" "${module[@]}" -o "$b/p193-b.$ext"
"${cc[@]}" "$source" "${link[@]}" -o "$program"
if [[ $ext = dll ]]; then
  a=$(cygpath -m "$a")
  b=$(cygpath -m "$b")
  provider=$(cygpath -m "$provider")
  # Pass the two-directory search list and its empty fields unchanged.
  export MSYS2_ARG_CONV_EXCL='*'
fi
"$program" "$provider" "$discovery" "$a" "$b" "$b/../path a" "$a/../path b" \
  "$a/p193-a.$ext" "$b/p193-b.$ext" "$a$separator$separator$b$separator" |
  tr -d '\r' | tee "$root/plugins-$discovery.csv"
grep -Fxq "$discovery,16,8,32,32,64" "$root/plugins-$discovery.csv"
