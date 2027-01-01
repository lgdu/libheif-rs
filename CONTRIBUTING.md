# Contributing

Use the stable Rust toolchain with rustfmt and Clippy. Keep the minimum supported Rust version in the workspace manifest in mind. Install pkg-config and libde265 development files for HEIC. AVIF needs a C compiler, pkg-config and dav1d development files. For the optional `encode` features, install a C compiler, x265 development files for HEIC and libaom development files for AVIF. Encoding comparisons also require NumPy and FFmpeg with the `hevc` and `libaom-av1` decoders. Use `cargo test -p heif-core --locked` for container-only work.

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --all-features --locked
cargo doc --workspace --all-features --no-deps --locked
```

- Add small, deterministic tests for normal inputs and error handling. Prefer constructing data in memory. Keep `heif-core` safe Rust. Propose native adapters separately and specify buffer ownership, lifetime and threading rules.
- Do not attach personal photos, client files, metadata dumps, local paths, raw profiles or per-image logs to a commit, issue or PR. A short synthetic input or a generator is preferable. Check the license before redistributing any third-party data or code.
- For performance changes, include the compared revisions, build options, CPU and thread budget, native codec versions, workload and quality settings. Report encode and decode separately. State whether the input can be reproduced publicly. See the [benchmark protocol](docs/benchmarks.zh-CN.md).
- Submit code you have the right to contribute under LGPL-3.0-or-later. Preserve relevant notices and credit upstream work where applicable.

## Compatibility inventory

The [matrix](docs/compatibility.zh-CN.md) uses the same release archive and SHA-256 as the benchmark. On Linux x86-64, install the [reference dependencies](docs/guide/performance.md#benchmark-upstream-libheif-on-linux), GCC/G++, binutils, Python 3.10+ with pip and NumPy, and FFmpeg with AVIF, libaom and HEVC support. The pinned libclang wheel is a documentation tool only. These commands do not need a photo directory.

```sh
benchmarks/libheif/build.sh
python3 -m pip install --no-deps --require-hashes --target target/compat-tools -r tools/compatibility/requirements.txt
export PYTHONPATH="$PWD/target/compat-tools"
python3 tools/compatibility/matrix.py --check --library target/libheif-bench/install/lib/libheif.so --html target/compatibility.html
python3 -m unittest discover -s tools/compatibility -v
cargo build --release --locked -p heif-avif --example decode
python3 tools/compatibility/probe.py
cargo build --release --locked -p heif-heic --features bench,encode --example heic-encode-worker
python3 benchmarks/libheif/check_small_heic.py
```

Open `target/compatibility.html` locally for search and filters. For a source-only refresh, pass the verified tarball with `--archive PATH` and omit `--library`. Run `python3 tools/compatibility/matrix.py` without `--check` to regenerate the Markdown report and CSV files. Commit both inputs and outputs.

The [current audit](docs/feature-audit.zh-CN.md) and [row data](docs/feature-audit.csv)
cover the full feature inventory. Open the HTML report with `#F059`, `#rust`,
`#pending` or `#devices` to inspect a feature, missing implementations,
outstanding checks or physical device work. Export downloads every matching row.
The [P23 review](docs/p23/review.csv), [P24.0 baseline](docs/p24/baseline.csv)
and [P25.0 baseline](docs/p25/baseline.csv) are independent snapshots.
Use the [P25 replay guide](docs/p25.zh-CN.md#如何复核)
for native observations, public inputs and package checks. To audit the saved
evidence without downloading samples, run the following commands.

```sh
python3 -m unittest discover -s benchmarks/c-api -p 'test_p24*.py'
python3 -m unittest discover -s tools/compatibility -p 'test_p24.py'
python3 -m unittest discover -s benchmarks/c-api -p 'test_p25*.py'
python3 -m unittest discover -s tools/compatibility -p 'test_p25*.py'
python3 benchmarks/sequence/p232/tail_report.py docs/p25 --controls docs/p24 --check
python3 benchmarks/sequence/p232/negotiation_report.py docs/p25 --check
python3 benchmarks/sequence/p232/caps_report.py docs/p25 --check
```

For the interactive checks, install Playwright and its Chromium and Firefox
browsers. Run `python3 tools/compatibility/check_view.py target/compatibility.html`.
These tests derive the expected filtered counts and CSV rows from the audit.

### Reviewing a feature

1. Look up the stable ID and pass condition in [acceptance.tsv](tools/compatibility/acceptance.tsv). The scope digest in [feature_audit.py](tools/compatibility/feature_audit.py) covers the reference version, ID, module, name, original scope, upstream location and condition. Preserve [features-p23.tsv](tools/compatibility/features-p23.tsv) and earlier review files as historical inputs.
2. Update that ID in [feature-audit.tsv](tools/compatibility/feature-audit.tsv). Use literal tabs, a single line per record, `-` for an empty field and space-separated repository paths. Cite implementation files separately from tests or measured rows. Describe the input, observable result and remaining limit. Re-run the relevant checks before promoting a row.
3. Record implementation and verification separately. A missing implementation needs an explicit Rust gap. A verified behavior needs a complete implementation and evidence for every part of its contract. A reproducible difference needs an explanation. Keep a missing test, a reference limitation, a third-party incompatibility, a device check and an intentional policy or precision difference in separate columns. Several can apply at once. Preserve negative and regression cases.
4. Regenerate, run `--check` and the unit tests above. The feature percentages use the full set of IDs with equal weight. The tests replay historical snapshots separately and exercise changes in either direction. Do not pin a live count or infer verification from API availability.

Put exploratory cases in the next review plan. A changed acceptance condition requires a new edition, a migration note explaining every affected ID, review of the canonical scope digest and an explicit comparison with the previous edition. Keep earlier results available.

### Other inventories
- For the 186 options in the [P25 configuration baseline](docs/p25/config-baseline.csv), edit [p25-config.tsv](tools/compatibility/p25-config.tsv) and cite the test or comparison supporting each decision. Check both the observed defaults and the effect of the setting. Preserve the baseline, including the original source locations.
- For an extracted row outside the P25 review, copy the table stem and the exact category, module, name and upstream location into [status.tsv](tools/compatibility/status.tsv). Supply implementation, verification, gap, repository evidence paths separated by spaces and phase. Use the existing Chinese labels. Include a reproducible test or a comparison report for every verified claim. Duplicate keys, obsolete entries and missing evidence paths fail validation.
- Keep C ABI claims distinct from Rust equivalents. A similar test is a lead. Mark a port verified only after checking the original inputs, assertions and conditional branches. When a known difference starts matching, review it, update the matrix and keep a positive regression case in [the AVIF probe](tools/compatibility/probe.py) or [the HEIC comparison tests](benchmarks/libheif/test_benchmark.py).
- For an upstream bump, update the benchmark and inventory pins together. Review the header manifest, release-specific extraction checks, options, registration forms, test counts and changed source anchors before accepting regenerated output. Run the reference export check on a clean build. Check upstream licensing and attribution when porting code.

The upstream declarations and test identifiers are indexed from [strukturag/libheif](https://github.com/strukturag/libheif/tree/v1.23.7). Refer to the linked source files for authors, copyright notices and applicable licenses. The repository distributes no upstream test media in this inventory.
