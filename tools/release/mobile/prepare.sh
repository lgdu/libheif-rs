#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Fetch once per clean workspace. Compilation below runs with Cargo offline.
source "$(dirname "$0")/env.sh"
mkdir -p "$cache" "$out" "$src" "$work/headers/libheif" "$work/wrapper/.cargo"
fetch() {
    local url=$1 file=$2
    if [[ ! -s "$cache/$file" ]]; then
        curl -q -fLsS --retry 3 --proto '=https' --proto-redir '=https' "$url" -o "$cache/$file.part"
        mv "$cache/$file.part" "$cache/$file"
    fi
}
fetch https://downloads.videolan.org/pub/videolan/dav1d/1.5.3/dav1d-1.5.3.tar.xz dav1d-1.5.3.tar.xz
fetch https://storage.googleapis.com/aom-releases/libaom-3.13.1.tar.gz libaom-3.13.1.tar.gz
fetch https://github.com/lgdu/libde265-rs/releases/download/v0.1.2/libde265-rs-0.1.2-source.tar.gz libde265-rs-0.1.2-source.tar.gz
fetch https://github.com/strukturag/libheif/releases/download/v1.23.7/libheif-1.23.7.tar.gz libheif-1.23.7.tar.gz
fetch https://deb.debian.org/debian/pool/main/x/x265/x265_3.5.orig.tar.gz x265_3.5.orig.tar.gz
(cd "$cache"; "${digest[@]}" -c "$here/inputs.sha256")
for archive in dav1d-1.5.3.tar.xz libaom-3.13.1.tar.gz libde265-rs-0.1.2-source.tar.gz libheif-1.23.7.tar.gz; do
    tar -xf "$cache/$archive" -C "$work"
done
tar -xf "$cache/x265_3.5.orig.tar.gz" -C "$work" x265_3.5/source/x265.h x265_3.5/source/x265_config.h.in
repo=$(git -C "$here" rev-parse --show-toplevel)
test "$(git -C "$repo" rev-parse "$source_rev^{commit}")" = "$source_rev"
git -C "$repo" archive "$source_rev" | tar -x -C "$src"
echo "$source_rev" > "$work/COMMIT"
# Use single copies of the Rust runtime and allocator, including for static clients.
# The wrapper changes only the crate types in two extracted manifests.
(cd "$src"; cargo vendor --locked --versioned-dirs "$work/vendor" >"$work/wrapper/.cargo/config.toml")
python3 "$here/prepare.py" "$work"
(
    cd "$work/wrapper"
    cp "$src/Cargo.lock" Cargo.lock
    cargo metadata --offline --format-version 1 > /dev/null
    python3 "$here/prepare.py" "$work" --check-lock
)
echo "Prepared $sdk and libde265-rs v0.1.2"
