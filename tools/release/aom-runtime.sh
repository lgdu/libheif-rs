#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Build the SDK and diagnostic adapters against exactly the same libaom ABI.
set -euo pipefail
out=${1:?path for runtime object}
libdir=$(pkg-config --variable=libdir aom)
version=$(pkg-config --modversion aom)
soname=$(readelf -dW "$libdir/libaom.so" | sed -nE 's/.*\(SONAME\).*\[(libaom\.so\.[0-9]+)\].*/\1/p')
[[ "$soname" =~ ^libaom\.so\.[0-9]+$ && "${version%%.*}" =~ ^[0-9]+$ ]]
read -ra flags <<< "$(pkg-config --cflags aom)"
"${CC:-cc}" -O2 -std=c11 -Wall -Wextra -Werror -fPIC -fvisibility=hidden \
    "${flags[@]}" "-DHEIF_AOM_SONAME=\"$soname\"" "-DHEIF_AOM_MAJOR=${version%%.*}" \
    -c "$(dirname "$0")/aom-runtime.c" -o "$out"
symbols=$(nm --defined-only "$out" | awk '$3 ~ /^__wrap_aom_/ { print "--wrap=" substr($3, 8) }' | paste -sd, -)
[[ "$symbols" == --wrap=aom_* ]]
printf '%s\n' "$soname" > "$out.soname"
printf '%s\n' "$symbols"
