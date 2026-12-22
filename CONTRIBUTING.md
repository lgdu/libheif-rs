# Contributing

Use the stable Rust toolchain with rustfmt and Clippy. Keep the minimum supported Rust version in the workspace manifest in mind. Install pkg-config and libde265 development files for HEIC. AVIF needs a C compiler, pkg-config and dav1d development files. Install the libaom development package for the optional `encode` feature. AVIF encoding comparisons also require NumPy and FFmpeg with the `libaom-av1` decoder. Use `cargo test -p heif-core --locked` for container-only work.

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
