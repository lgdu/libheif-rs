#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Linux. Run after build-alt.sh, using the same codec libraries.
set -euo pipefail
cd "$(dirname "$0")/../.."
work=$(realpath "${ALT_WORK:-target/alt-encoders}")
b="$work/oracle"
deps="$work/deps"
multi=$(cc -print-multiarch 2>/dev/null || cc -dumpmachine)
packages="$deps/lib/pkgconfig:$deps/usr/lib/$multi/pkgconfig"
case ${1:-} in
  "") export PKG_CONFIG_PATH="$packages${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}" ;;
  --svt4)
    : "${SVT4_LIBRARY_PATH:?set the SVT 4.x and libheif runtime search path}"
    export PKG_CONFIG_PATH="${PKG_CONFIG_PATH:+$PKG_CONFIG_PATH:}$packages"
    pkg-config --atleast-version=4.0.0 SvtAv1Enc
    ;;
  *) echo "usage: $0 [--svt4]" >&2; exit 2 ;;
esac
export LD_LIBRARY_PATH="$b/libheif:$deps/lib:$deps/usr/lib/$multi${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
src="$PWD/target/libheif-bench/libheif-1.23.7"
export AV1_PARAMETERS_REFERENCE="$work/av1-parameters-reference"
"${CXX:-c++}" -O2 -std=c++17 -Wall -Wextra -I"$b" -I"$src/libheif/api" -I"$src/include" \
  benchmarks/sequence/av1_parameters_reference.cc -L"$b/libheif" -Wl,-rpath,"$b/libheif" \
  -lheif -o "$AV1_PARAMETERS_REFERENCE"
if [[ ${1:-} == --svt4 ]]; then
  export AV1_REFERENCE_BIN="$AV1_PARAMETERS_REFERENCE"
  export AV1_PARAMETERS_REFERENCE="$work/av1-parameters-reference-svt4"
  export SVT4_LIBRARY_PATH SVT4_LOADER
  cat > "$AV1_PARAMETERS_REFERENCE" <<'WRAPPER'
#!/usr/bin/env bash
set -eu
path="$SVT4_LIBRARY_PATH:${LD_LIBRARY_PATH:-}"
if [[ -n ${SVT4_LOADER:-} ]]; then
  exec "$SVT4_LOADER" --library-path "$path" "$AV1_REFERENCE_BIN" "$@"
fi
LD_LIBRARY_PATH="$path" exec "$AV1_REFERENCE_BIN" "$@"
WRAPPER
  chmod +x "$AV1_PARAMETERS_REFERENCE"
fi
cargo test --locked -p heif-avif --features rav1e,svt --test parameters -- --include-ignored --nocapture --test-threads=1
