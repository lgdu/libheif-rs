#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Reuse the upstream bindings and examples without vendoring either into this tree.
set -euo pipefail
cd "$(dirname "$0")/../.."
src=$(realpath "${LIBHEIF_SOURCE:-target/libheif-bench/libheif-1.23.7}")
prefix=$(realpath "${LIBHEIF_PREFIX:-target/libheif-bench/install}")
work=$(realpath -m "${C_API_WORK:-target/c-api}")
export PKG_CONFIG_PATH="$prefix/lib/pkgconfig:${PKG_CONFIG_PATH:-}" GO111MODULE=off
mkdir -p "$work/go-tests/go/heif"
cp "$src/go/heif/heif.go" "$src/go/heif/heif_test.go" bindings/go/interop_test.go "$work/go-tests/go/heif/"
ln -sfn "$src/examples" "$work/go-tests/examples"
export GOPATH="$work/go-tests"
mkdir -p "$GOPATH/src/github.com/strukturag/libheif"
ln -sfn "$work/go-tests/go" "$GOPATH/src/github.com/strukturag/libheif/go"
export HEIF_TEST_RELATIONS="$work/go-tests/mixed.avif"
LD_LIBRARY_PATH="$prefix/lib:${LD_LIBRARY_PATH:-}" "$work/author" "$prefix/lib/libheif.so.1" avif mixed "$HEIF_TEST_RELATIONS"
cd "$work/go-tests/go/heif"
go build -o "$work/go-race" "$src/tests/test-race.go"
go test -c -o "$work/go-client"
for lib in "$prefix/lib" "$work/rust";do
    export LD_LIBRARY_PATH="$lib:${LD_LIBRARY_PATH:-}" LD_BIND_NOW=1
    "$work/go-client" -test.v
    "$work/go-race" "$HEIF_TEST_RELATIONS"
done
