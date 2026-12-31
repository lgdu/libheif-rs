#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
set -euo pipefail
src=$(dirname "$0")
for name in probe compact attachments surface signal camera edges lanes bounded ../brands ../p141d_alpha; do
    cc -std=c11 -O2 -Wall -Wextra -Werror -Wno-unused-function -I"$P235_REF/../include" \
        "$src/$name.c" -L"$P235_REF" -Wl,-rpath-link,"$P235_REF:$LD_LIBRARY_PATH" -lheif -ldl \
        -o "$P235_WORK/${name##*/}"
done
