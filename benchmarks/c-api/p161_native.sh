#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Run stock 1.23.7 heif-info and a constrained C decoder against one installation.
set -euo pipefail
source_tree="${1:?path to the upstream release source}"
headers="${2:?path to installed headers}"
provider="${3:?absolute path to the provider library}"
out="${4:?scratch directory}"
mkdir -p "$out"
grid="$out/checker-1024.heic"
if [[ ! -f "$grid" ]]; then
  curl --retry 3 -fsSL https://raw.githubusercontent.com/tbraun96/heic-rs/6d22e9208ec35399cf1e886fc9be9fe99ed222d2/tests/fixtures/checker-1024.heic -o "$grid"
fi
echo "f24a3b6ae495605e179bd34ae282047dcc4581819eb53041db34c9fdb66648cd  $grid" | if command -v sha256sum >/dev/null; then sha256sum -c -; else shasum -a 256 -c -; fi
libdir="$(dirname "$provider")"
flags=("$provider")
case "$(uname -s)" in
  Darwin) flags+=("-Wl,-rpath,$libdir"); export DYLD_LIBRARY_PATH="$libdir" ;;
  MINGW*|MSYS*) export PATH="$libdir:$PATH" ;;
  Linux) export LD_LIBRARY_PATH="$libdir${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" ;;
  *) exit 2 ;;
esac
"${CXX:-c++}" -std=c++17 -DHAVE_UNISTD_H -I"$headers" -I"$source_tree/libheif/api" \
  -I"$source_tree/libheif" "$source_tree/examples/heif_info.cc" "$source_tree/examples/common.cc" \
  "${flags[@]}" -o "$out/info"
"${CC:-cc}" -std=c11 -I"$headers" benchmarks/c-api/p161_client.c "${flags[@]}" -o "$out/pixels"
inputs=("$source_tree/examples/example.heic" "$source_tree/examples/example.avif" "$grid")
for file in "${inputs[@]}"; do
  "$out/info" "$file" > "$out/$(basename "$file").txt"
  "$out/info" -d "$file" > "$out/$(basename "$file").boxes"
  grep -q ftyp "$out/$(basename "$file").boxes"
  grep -E 'image: .+primary' "$out/$(basename "$file").txt"
done
"$out/pixels" "${inputs[@]}" | tr -d '\r' > "$out/decoded.txt"
cat "$out/decoded.txt"
tr -d '\r' < benchmarks/c-api/p161_expected.txt > "$out/expected.txt"
diff -u "$out/expected.txt" "$out/decoded.txt"

# Unmodified upstream command-line application and Y4M writer. Check both
# images in the collection, odd-sized AVIF, and a four-tile HEIC.
"${CXX:-c++}" -std=c++17 -DHAVE_UNISTD_H -I"$headers" -I"$source_tree/libheif/api" \
  -I"$source_tree/libheif" -I"$source_tree" "$source_tree/examples/"{heif_dec,common}.cc \
  "$source_tree/heifio/"{encoder,encoder_y4m}.cc "${flags[@]}" -o "$out/heif-dec"
for file in "${inputs[@]}"; do
  "$out/heif-dec" "$file" "$out/$(basename "$file").y4m"
done
(
  cd "$out"
  if command -v sha256sum >/dev/null; then sha256sum -c -; else shasum -a 256 -c -; fi
) <<'HASHES'
d2a9400edb708cf5280f956b139d15562e30e1d541a85474495116b5a7008456  checker-1024.heic.y4m
ebf8f12da009d8455053db25797082a314efaa29d3eec197c01b8fdcc1a57038  example.avif.y4m
422e831ede08a9ed55c7331154b06e3380f754a9374f78ffe548499baaebac29  example.heic-1.y4m
8f49af706ad3ca5fee2fd650c8cbe6b5980887bdedf26eef4f426e1bcb3cf4f0  example.heic-2.y4m
HASHES
