#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Sourced by the builders. Never use the checkout or a device as scratch space.
set -euo pipefail
export LC_ALL=C
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# Release archives are immutable. Checkout tests use only the checked-out
# commit, keep dependencies pinned, and cannot consume the release tarball.
case ${MOBILE_CORE:-release} in
    release)
        if [[ -d $here/offline ]]; then
            version=$(cat "$here/VERSION")
            source_rev=$(cat "$here/COMMIT")
        else
            version=0.3.0
            source_rev=$(git -C "$here" rev-parse --verify "refs/tags/v$version^{commit}")
        fi
        ;;
    checkout)
        if [[ -d $here/offline ]]; then
            echo "Checkout mode requires a source checkout" >&2
            exit 1
        fi
        source_rev=$(git -C "$here" rev-parse --verify 'HEAD^{commit}')
        version=$(git -C "$here" show "$source_rev:Cargo.toml" |
            python3 -c 'import sys,tomllib; print(tomllib.load(sys.stdin.buffer)["workspace"]["package"]["version"])')
        if [[ -n ${GITHUB_SHA:-} && $source_rev != "$GITHUB_SHA" ]]; then
            echo "Mobile checkout and workflow revisions disagree" >&2
            exit 1
        fi
        ;;
    *) echo "MOBILE_CORE must be release or checkout" >&2; exit 1 ;;
esac
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ && $source_rev =~ ^[0-9a-f]{40}$ ]]
sdk=libheif-rs-$version
api=24
ios_min=14.0
jobs=${JOBS:-4}
: "${MOBILE_WORK:?set MOBILE_WORK to a dedicated build directory}"
mkdir -p "$MOBILE_WORK"
work=$(cd "$MOBILE_WORK" && pwd)
case "$work" in *" "*|*"'"*) echo "Use a build path without spaces or quotes" >&2; exit 2;; esac
src=$work/$sdk
upstream=$work/libheif-1.23.7
decoder=$work/libde265-rs-0.1.2
cache=$work/cache
out=$work/dist
export CARGO_INCREMENTAL=0
export CARGO_BUILD_JOBS="$jobs"
case $(uname -s) in
    Darwin) digest=(shasum -a 256);;
    Linux) digest=(sha256sum);;
    *) echo "Build on Linux or macOS" >&2; exit 1;;
esac

# Offline source kits may supply the pinned external fixture explicitly.
# Keep the file out of the products and of the example project archives.
prepare_large_grid() {
    local dest=$1
    if [[ -n ${MOBILE_LARGE_HEIC:-} ]]; then
        python3 "$here/large.py" "$dest" --file "$MOBILE_LARGE_HEIC"
    elif [[ ${MOBILE_CORE:-release} == checkout ]]; then
        python3 "$here/large.py" "$dest" --source "$src" --data "$work/public" --fetch
    fi
}
