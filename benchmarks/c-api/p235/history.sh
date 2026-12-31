#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Sourced by p222_native.sh. Current headers must stay off the include path
# when compiling a historical client.
python3 "$src/p235/history.py" prepare "$headers"
"${CC:-cc}" -std=gnu11 "${common[@]}" -Wno-deprecated-declarations "$work/layout.c" -o "$work/layout"
"$work/layout" >"$work/enum.txt"
while read -r version opts; do
    old="$work/old/$version"
    if [[ $version == 1.23.7 ]]; then old="$headers"; fi
    for lang in c cxx; do
        if [[ $lang == c ]]; then code=("${CC:-cc}" -x c -std=c11); else code=("${CXX:-c++}" -x c++ -std=c++17); fi
        "${code[@]}" -isystem "$old" -DOPTIONS_VERSION="$opts" -O1 -Wall -Wextra -Werror \
            -Wno-deprecated-declarations "$src/p235/history.c" -x none \
            "$ref" "${link[@]}" -o "$work/app-$version-$lang"
    done
done < "$work/versions"
