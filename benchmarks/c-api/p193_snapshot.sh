#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Both runners independently resolve the SAME historical Ubuntu archive.
# Only run inside fresh Ubuntu containers. The build container has no network.
set -euo pipefail
test -f /.dockerenv
cd /snapshot
export LC_ALL=C
snapshot=20261227T000000Z
# Explicit snapshot URL on both architectures. Avoid mixing in host mirrors,
# phased update rolls or a lookup of the current release index.
cat > /etc/apt/sources.list.d/ubuntu.sources <<SOURCES
Types: deb
URIs: https://snapshot.ubuntu.com/ubuntu/$snapshot/
Suites: noble noble-updates noble-security
Components: main universe
Signed-By: /usr/share/keyrings/ubuntu-archive-keyring.gpg
SOURCES
cat > /etc/apt/apt.conf.d/99snapshot <<'APT'
APT::Get::Always-Include-Phased-Updates "true";
APT::Update::Error-Mode "any";
Acquire::Retries "4";
Acquire::By-Hash "false";
Acquire::Languages "none";
Acquire::https::CaInfo "/snapshot/ca-certificates.crt";
APT
snapshot_indices() {
    cd /snapshot/indices
    # Verify the signed archives in addition to APT's authentication and
    # package checks. The three releases are common to amd64 and arm64.
    test "$(find . -maxdepth 1 -name '*_InRelease' | wc -l)" -eq 3
    for suite in noble noble-updates noble-security; do
        case "$suite" in
            noble) hash=cdb2f31d809f589719a53c6ad15f255b27569c4059542ada282aaa21b8e164b0 ;;
            noble-updates) hash=b96239c0b42ea62ab8d72c251c299620e20a88c5e40464c7631be6d8d21a09c6 ;;
            noble-security) hash=86aeef80eab9479c7ca78da3864c55897b25b00760dd48f321b5b567345e7436 ;;
        esac
        printf '%s  %s\n' "$hash" *"_dists_${suite}_InRelease" | sha256sum --check --strict -
    done
    cd /snapshot
}
case "$1" in
  resolve)
    bash source/benchmarks/c-api/p183_snapshot.sh resolve
    snapshot_indices
    ;;
  build)
    snapshot_indices
    bash source/benchmarks/c-api/p183_snapshot.sh build
    cd /project
    export PATH="/toolchain/bin:$PATH" CARGO_HOME=/cargo CARGO_NET_OFFLINE=true
    export PKG_CONFIG_PATH="$PWD/target/c-api/de265/lib/pkgconfig"
    export LD_LIBRARY_PATH="$PWD/target/c-api/de265/lib" LIBRARY_PATH="$PWD/target/c-api/de265/lib"
    bash benchmarks/c-api/p193_plugins.sh
    cp target/c-api/p193-plugins.csv /result/
    # Keep this opt-in build separate from the packaged default library.
    sha256sum target/release/libheif.so > /result/discovery.sha256
    if [[ -d /snapshot/release ]]; then
        bash benchmarks/c-api/p204_sdk.sh /result/release /snapshot/release /snapshot/vendor
        cmp /result/p193-plugins.csv /result/release/plugins.csv
    fi
    ;;
  *) exit 2 ;;
esac
