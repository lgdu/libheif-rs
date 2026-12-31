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

The [P23 review](docs/p23/review.csv) records a separate result, limit and next test for
each partial feature. Use the device filter in the HTML view to find the six entries
with hardware checks still pending. The [replay guide](docs/p23.zh-CN.md#如何复核)
describes how to reproduce the tables. To recheck the saved reports without any
external samples, use the following two commands.

```sh
python3 -m unittest discover -s benchmarks/c-api -p 'test_p23*.py'
python3 -m unittest discover -s tools/compatibility -p 'test_p23.py'
```

- Edit [features.tsv](tools/compatibility/features.tsv) for scoped behavior and evidence. Keep the release file and a unique source anchor where possible. Update [report.py](tools/compatibility/report.py) when the interpretation changes.
- For an extracted row, copy the table stem and the exact category, module, name and upstream location into [status.tsv](tools/compatibility/status.tsv). Supply implementation, verification, gap, repository evidence paths separated by spaces and phase. Use the existing Chinese labels. Include a reproducible test or a comparison report for every verified claim. Duplicate keys, obsolete entries and missing evidence paths fail validation.
- Keep C ABI claims distinct from Rust equivalents. A similar test is a lead. Mark a port verified only after checking the original inputs, assertions and conditional branches. When a known difference starts matching, review it, update the matrix and keep a positive regression case in [the AVIF probe](tools/compatibility/probe.py) or [the HEIC comparison tests](benchmarks/libheif/test_benchmark.py).
- For an upstream bump, update the benchmark and inventory pins together. Review the header manifest, release-specific extraction checks, options, registration forms, test counts and changed source anchors before accepting regenerated output. Run the reference export check on a clean build. Check upstream licensing and attribution when porting code.

The upstream declarations and test identifiers are indexed from [strukturag/libheif](https://github.com/strukturag/libheif/tree/v1.23.7). Refer to the linked source files for authors, copyright notices and applicable licenses. The repository distributes no upstream test media in this inventory.
