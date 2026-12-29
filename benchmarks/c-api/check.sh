#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Linux x86-64 or AArch64. Run after benchmarks/libheif/build.sh.
set -euo pipefail
cd "$(dirname "$0")/../.."
export LC_ALL=C
prefix=$(realpath "${LIBHEIF_PREFIX:-target/libheif-bench/install}")
work=$(realpath -m "${C_API_WORK:-target/c-api}")
build=$(realpath -m "${CARGO_TARGET_DIR:-target}")
example="$PWD/target/libheif-bench/libheif-1.23.7/examples/example.heic"
mkdir -p "$work/rust"

# Match benchmarks/libheif/build.sh. The standalone color initializer depends
# on this switch (the nested decode/encode defaults do not).
HEIF_RS_DISABLED="${HEIF_RS_DISABLED:+$HEIF_RS_DISABLED,}sharpyuv" \
    cargo build --release --locked -p heif-capi --target-dir "$build"
install -m755 "$build/release/libheif.so" "$work/rust/libheif.so.1"
install -m644 "$build/release/libheif.a" "$work/rust/libheif.a"
ln -sfn libheif.so.1 "$work/rust/libheif.so"
python3 benchmarks/c-api/abi.py --prefix "$prefix" --work "$work/abi" \
    --rust-library "$work/rust/libheif.so.1" --check
flags=(-std=c11 -O2 -Wall -Wextra -Werror -Wno-deprecated-declarations -fPIC -I"$prefix/include" -L"$prefix/lib")
"${CC:-cc}" "${flags[@]}" "$PWD/target/libheif-bench/libheif-1.23.7/examples/test_c_api.c" -lheif -o "$work/upstream-c"
"$work/upstream-c"
clients=(areas brands display derived author contract client options reader limits warnings stream progress metadata relations profiles writable encoders write_controls encode_parameters sequence annotations components plugins)
for test in "${clients[@]}"; do
    "${CC:-cc}" "${flags[@]}" "benchmarks/c-api/$test.c" -lheif -ldl -lcrypto -pthread -lm -o "$work/$test"
    readelf -d "$work/$test" | grep -F 'Shared library: [libheif.so.1]'
done
"${CXX:-c++}" -std=c++17 "${flags[@]:1}" benchmarks/c-api/consumer.cc \
    -lheif -ldl -lcrypto -pthread -lm -o "$work/consumer"
readelf -d "$work/consumer" | grep -F 'Shared library: [libheif.so.1]'

"${CXX:-c++}" -std=c++17 "${flags[@]:1}" benchmarks/c-api/author.cc \
    -lheif -ldl -lcrypto -pthread -lm -o "$work/author-cpp"
readelf -d "$work/author-cpp" | grep -F 'Shared library: [libheif.so.1]'
"${CXX:-c++}" -std=c++17 "${flags[@]:1}" benchmarks/c-api/display.cc \
    -lheif -ldl -lcrypto -pthread -lm -o "$work/display-cpp"
readelf -d "$work/display-cpp" | grep -F 'Shared library: [libheif.so.1]'
"${CXX:-c++}" -std=c++17 "${flags[@]:1}" benchmarks/c-api/derived.cc \
    -lheif -ldl -lcrypto -pthread -lm -o "$work/derived-cpp"
readelf -d "$work/derived-cpp" | grep -F 'Shared library: [libheif.so.1]'
"${CXX:-c++}" -std=c++17 "${flags[@]:1}" benchmarks/c-api/wrappers.cc \
    -lheif -ldl -o "$work/wrappers"
readelf -d "$work/wrappers" | grep -F 'Shared library: [libheif.so.1]'
mkdir -p "$work/fixtures"
"${CC:-cc}" "${flags[@]}" -shared benchmarks/c-api/plugin_fixture.c -lheif -o "$work/fixtures/codec.so"
python3 benchmarks/c-api/encode.py --work "$work" --prefix "$prefix" --compile-only
# The symbol probe alone is insufficient. These clients together must
# reference every entry point in the currently exported subset.
nm -D -u "$work"/{contract,client,options,reader,limits,warnings,stream,progress,metadata,relations,profiles,consumer,writable,encoders,write_controls,encode_parameters,encode-c,encode-cpp,author,author-cpp,derived,derived-cpp,areas,brands,display,display-cpp,sequence,annotations,components,plugins,wrappers} | awk '/ U heif_/ {print $NF}' | sort -u > "$work/calls"
tail -n +2 docs/c-abi-rust.csv | cut -d, -f1 | sort > "$work/exports"
diff -u "$work/exports" "$work/calls"

data="$PWD/target/libheif-bench/libheif-1.23.7/tests/data"
python3 -m unittest discover -s benchmarks/c-api
for library in "$prefix/lib" "$work/rust"; do
    (
        export LD_LIBRARY_PATH="$library${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
        export LD_BIND_NOW=1
        export HEIF_OPTIONS_PROVIDER="$library/libheif.so.1"
        "$work/contract" "$example" > "$work/contract.csv"
        "$work/client" "$library/libheif.so.1" "$example" borrow > "$work/borrow"
        "$work/client" "$library/libheif.so.1" "$example" copy > "$work/copy"
        {
            "$work/options" heic "$data/clap_cropped.heic"
            "$work/options" avif "$data/clap_cropped_irot_imir.avif"
            "$work/options" alpha "$data/with-alpha-512x512.heic"
        } > "$work/options.csv"
        {
            for file in "$data/clap_cropped_irot_imir.avif" "$data/with-alpha-512x512.heic"; do
                for mode in native passthrough raw native8 rgb-be rgb-le rgba-be rgba-le; do
                    "$work/client" "$library/libheif.so.1" "$file" borrow "$mode"
                done
            done
        } > "$work/planes"
        {
            echo version,case,stage,code,subcode,width,height,fnv64,payload_requested,released_errors
            HEIF_READER_PROVIDER="$library/libheif.so.1" "$work/reader" "$example"
        } > "$work/c-reader.csv"
        {
            echo case,value,stage,code,subcode
            "$work/limits" "$library/libheif.so.1" "$example"
        } > "$work/c-limits.csv"
        {
            echo fixture,case,pass,warnings,codes,message_fnv64
            "$work/warnings" "$library/libheif.so.1" "$data/clap_cropped.heic" "$data/clap_cropped_irot_imir.avif"
        } > "$work/c-warnings.csv"
        {
            for file in "$example" "$data/clap_cropped_irot_imir.avif" "$data/with-alpha-512x512.heic"; do
                for test in metadata relations profiles consumer; do
                    "$work/$test" "$library/libheif.so.1" "$file"
                done
            done
        } > "$work/catalog"
        for version in 1 2; do
            "$work/stream" "$library/libheif.so.1" "$example" "$version" > "$work/stream.result"
            # Callback batching and read-ahead may differ between providers.
            head -n 1 "$work/stream.result" | cmp "$work/borrow" -
        done
    )
    for name in reader limits warnings; do
        diff -u "docs/c-$name.csv" "$work/c-$name.csv"
    done
    cmp "$work/borrow" "$work/copy"
    if [[ $library == "$prefix/lib" ]]; then
        cp "$work/contract.csv" "$work/reference.csv"
        cp "$work/borrow" "$work/reference.rgb"
        cp "$work/options.csv" "$work/reference.options"
        cp "$work/catalog" "$work/reference.catalog"
        cp "$work/planes" "$work/reference.planes"
    fi
done
diff -u "$work/reference.csv" "$work/contract.csv"
cmp "$work/reference.rgb" "$work/borrow"
diff -u "$work/reference.options" "$work/options.csv"
diff -u "$work/reference.planes" "$work/planes"
diff -u <(tail -n +2 docs/c-options.csv | grep -v '^grid') "$work/options.csv"
diff -u <(tail -n +2 docs/c-contract.csv) "$work/contract.csv"
diff -u "$work/reference.catalog" "$work/catalog"
python3 benchmarks/c-api/metadata_cases.py --work "$work" --prefix "$prefix" --rust "$work/rust/libheif.so.1" --check
python3 benchmarks/c-api/relation_cases.py --work "$work" --prefix "$prefix" --rust "$work/rust/libheif.so.1" --check
python3 benchmarks/c-api/profile_cases.py --work "$work" --original "$prefix/lib/libheif.so.1" --rust "$work/rust/libheif.so.1" --check
# Image construction and encoder parameter probes use the same executable
# twice. Check the entire public surface used here, including error returns.
for provider in original rust; do
    library="$prefix/lib"
    if [[ $provider == rust ]]; then library="$work/rust"; fi
    (
        export LD_LIBRARY_PATH="$library${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
        export LD_BIND_NOW=1
        for test in writable encoders encode_parameters; do
            "$work/$test" "$library/libheif.so.1" > "$work/$provider.$test"
        done
        "$work/write_controls" "$library/libheif.so.1" dump "$work/$provider.bin" > "$work/$provider.controls"
    )
done
for test in writable encoders encode_parameters controls; do
    diff -u "$work/original.$test" "$work/rust.$test"
done
for provider in original rust; do
    library="$prefix/lib"
    other=rust
    if [[ $provider == rust ]]; then library="$work/rust"; other=original; fi
    LD_LIBRARY_PATH="$library${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" LD_BIND_NOW=1 \
        "$work/write_controls" "$library/libheif.so.1" load "$work/$other.bin" > "$work/$provider.cross"
    diff -u "$work/original.controls" "$work/$provider.cross"
done
python3 benchmarks/c-api/write_controls.py --work "$work" --check
python3 benchmarks/c-api/encode.py --work "$work" --prefix "$prefix" --rust "$work/rust/libheif.so.1" --check
python3 benchmarks/c-api/author.py --work "$work" --original "$prefix/lib/libheif.so.1" --rust "$work/rust/libheif.so.1" --check
python3 benchmarks/c-api/derived.py --work "$work" --original "$prefix/lib/libheif.so.1" --rust "$work/rust/libheif.so.1" --check
python3 benchmarks/c-api/processing.py --work "$work" --original "$prefix/lib/libheif.so.1" --rust "$work/rust/libheif.so.1" --check
python3 benchmarks/c-api/extended.py --work "$work" --original "$prefix/lib/libheif.so.1" --rust "$work/rust/libheif.so.1" --check
echo "Same C and C++ binaries passed with the reference and Rust libraries."
