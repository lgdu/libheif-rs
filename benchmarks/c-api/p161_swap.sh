#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# All provider changes happen in a new private directory under the requested scratch path.
set -euo pipefail
prefix="$(realpath "${1:?original prefix}")"
original="$(realpath "${2:?plugin-enabled original libheif.so.1}")"
rust="$(realpath "${3:?Rust libheif.so.1}")"
old="$(realpath "${4:?previous Rust libheif.so.1}")"
grid="$(realpath "${5:?checker-1024.heic}")"
dir="$(mktemp -d "$(realpath "${6:?scratch}")/swap.XXXXXXXX")"
src="$PWD/benchmarks/c-api"
cd "$dir"
mkdir active fallback plugins
ln -s "$prefix/lib/libheif.so.1" fallback/libheif.so.1
export LD_BIND_NOW=1 LIBHEIF_PLUGIN_PATH="$dir/plugins" LC_ALL=C
export LD_LIBRARY_PATH="$dir/active:$dir/fallback${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
cc -std=c11 -I"$prefix/include" "$src/p161_client.c" -L"$prefix/lib" -lheif -o client
run() {
  local actual
  actual=$(ldd ./client | awk '/libheif.so.1 =>/{print $3}')
  test "$(realpath "$actual")" = "$(realpath "$2")"
  ./client "$grid" >"$1.txt" 2>"$1.err"
  if [[ "$1" != baseline ]]; then diff -u baseline.txt "$1.txt"; fi
  echo "$1,ok"
}
run baseline "$prefix/lib/libheif.so.1"
# Use a plain image for the old release as it predates the Grid-limit fix.
ln -s "$old" active/libheif.so.1
test "$(realpath "$(ldd ./client | awk '/libheif.so.1 =>/{print $3}')")" = "$old"
./client "$prefix/../libheif-1.23.7/examples/example.avif" > old.txt
grep -q '800x533 fa6ee36f0fba9dfd' old.txt
echo 'install,ok'
ln -s "$rust" active/new
mv -T active/new active/libheif.so.1
run upgrade "$rust"
mv active/libheif.so.1 saved
run uninstall "$prefix/lib/libheif.so.1"
mv saved active/libheif.so.1
run reinstall "$rust"
cc -shared -fPIC -x c - -Wl,-soname,libp161fixture.so -o dependency <<<'int p161_dependency(void) {return 1;}'
cc -std=c11 -shared -fPIC -I"$prefix/include" "$src/plugin_fixture.c" \
   -Wl,--no-as-needed ./dependency -Wl,-rpath,'$ORIGIN' -o fixture.so
cc -std=c11 -I"$prefix/include" "$src/p161_plugins.c" -L"$prefix/lib" -lheif -ldl -o plugins-client
for entry in original rust; do
  ln -sf "${!entry}" active/libheif.so.1
  mkdir "$entry"
  cp dependency fixture.so "$entry"
  ./plugins-client "$dir/$entry/fixture.so" "$entry/dependency" "$entry/libp161fixture.so" anchor > "$entry.txt"
  cat "$entry.txt"
done
diff -u original.txt rust.txt
mkdir unpinned
cp dependency fixture.so unpinned
./plugins-client "$dir/unpinned/fixture.so" unpinned/dependency unpinned/libp161fixture.so > unpinned.txt
diff -u rust.txt unpinned.txt
