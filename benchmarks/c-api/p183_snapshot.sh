#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Use only in disposable Ubuntu containers. Never install packages on the host.
set -euo pipefail
test -f /.dockerenv
export LC_ALL=C DEBIAN_FRONTEND=noninteractive
cd /snapshot
packages=(build-essential binutils cmake pkg-config curl git python3 libaom-dev libdav1d-dev
          libx265-dev libnuma-dev libssl-dev zlib1g-dev libbrotli-dev)
case "$1" in
  resolve)
    # APT verifies the signed distribution indices and every package. Preserve
    # the exact indices too, so the solver cannot change between clean builds.
    mkdir -p debs/partial
    apt-get update
    apt-get --download-only --no-install-recommends -o Dir::Cache::archives=/snapshot/debs \
      install -y "${packages[@]}"
    cp -a /var/lib/apt/lists indices
    sha256sum debs/*.deb indices/*InRelease *.tar.gz | sort -k2 > inputs.sha256
    ;;
  build)
    sha256sum --check --quiet inputs.sha256
    mkdir /cache
    cp debs/*.deb /cache/
    cp -a indices/. /var/lib/apt/lists/
    apt-get --no-download --no-install-recommends -o Dir::Cache::archives=/cache \
      install -y "${packages[@]}"
    dpkg-query -W -f='${binary:Package} ${Version} ${Architecture}\n' | sort > /result/installed.txt
    cp inputs.sha256 base.txt /result/
    export PATH="/toolchain/bin:$PATH" CARGO_HOME=/cargo CARGO_NET_OFFLINE=true
    mkdir /cargo
    cp vendor.toml /cargo/config.toml
    cp -R source /project
    cd /project
    mkdir -p target/{c-api/rust,libheif-bench}
    cp /snapshot/libde265-*.tar.gz target/c-api/
    cp /snapshot/libheif-*.tar.gz target/libheif-bench/
    bash benchmarks/c-api/native.sh reference
    export PKG_CONFIG_PATH="$PWD/target/c-api/de265/lib/pkgconfig"
    export LD_LIBRARY_PATH="$PWD/target/c-api/de265/lib" LIBRARY_PATH="$PWD/target/c-api/de265/lib"
    cargo build --offline --release --locked -p heif-capi
    cp target/release/libheif.so target/c-api/rust/libheif.so.1
    cp target/release/libheif.a target/c-api/rust/
    bash benchmarks/c-api/candidate.sh
    cp target/c-api/libheif-rs-*.tar.gz /result/
    cp target/c-api/stage.*/libheif-rs-*/packages.lock /result/
    cd /result
    sha256sum *.tar.gz > SDK.sha256
    ;;
  *) exit 2 ;;
esac
