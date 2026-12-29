#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Compile with the same headers as the encoder bridge. Output the exact
# versioned API name for the SDK and the separately linked timing probe.
set -euo pipefail
out=${1:?path for runtime object}
read -ra flags <<< "$(pkg-config --cflags x265)"
"${CC:-cc}" -O2 -std=c11 -Wall -Wextra -Werror -fPIC -fvisibility=hidden \
    "${flags[@]}" -c "$(dirname "$0")/x265-runtime.c" -o "$out"
symbol=$(nm --defined-only "$out" | awk '$3 ~ /^__wrap_x265_api_get_/ { print substr($3, 8) }')
[[ "$symbol" =~ ^x265_api_get_[0-9]+$ ]]
printf '%s\n' "$symbol"
