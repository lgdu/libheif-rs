# HEIC to RGB8 on ARM64 and x86-64

This is the end-to-end decode comparison in the [project README](../../README.md#heic-decode-performance).
The [public compatibility suite](../../docs/heic-public.zh-CN.md), [animation seeks](../../docs/heic-seek.zh-CN.md),
[B-picture and edit checks](../../docs/heic-reorder.zh-CN.md)
and [core-only measurements](../../docs/benchmarks.zh-CN.md) answer separate questions.

## What changed between the three builds?

| Name in the tables | Container, scheduling and pixels | HEVC decoder |
|---|---|---|
| Baseline | [libheif 1.23.7](https://github.com/strukturag/libheif/releases/tag/v1.23.7) | [libde265 1.1.3](https://github.com/strukturag/libde265/releases/tag/v1.1.3) |
| Same codec | [libheif-rs 1e2ddeb](https://github.com/lgdu/libheif-rs/tree/1e2ddeb67ab1e6cba21118758a2050f8caa21a93) | libde265 1.1.3 |
| Rust codec | libheif-rs 1e2ddeb | [libde265-rs v0.1.2](https://github.com/lgdu/libde265-rs/releases/tag/v0.1.2) |

Both Rust columns use the same executable. The driver checks which shared objects
the dynamic loader resolves before and after the run. The middle comparison isolates
the effect of replacing libheif while keeping the decoder. The last changes both
libraries. Every speedup and RSS change uses the **baseline on the same host, file
and CPU budget**.

## Machines and release verification

Both self-hosted Linux machines ran the same benchmark on 2026-12-24. Each
process inherited an affinity mask covering either the first listed CPU or both.

| Host | CPU | Logical CPU IDs | Linux | G++ | rustc |
|---|---|---|---|---|---|
| ARM64 | Neoverse N1 (`0xd0c`), NEON | 0, 1 | 6.17.0-1020-oracle | 13.3.0 | 1.85.0 |
| x86-64 | AMD EPYC, AVX2 | 0, 2 | 7.0.0-44-generic | 15.2.0 | 1.85.0 |

The upstream libraries came from the official source releases. For libde265-rs
we used the **published v0.1.2 Linux SDK** for each host. Both HEVC decoders
report `1.1.3` through the C API for ABI compatibility. The [build script](build-perf.sh)
verifies the archive digest and the SDK's `BUILD.txt`. The [driver](perf.py)
independently checks the SHA-256 of the resolved `libde265.so.0` against the
published library for that architecture. The [report script](perf_report.py)
rejects measurements with a different release or shared library.

These two hosts differ in CPU, kernel and compiler. Ratios describe the change
between builds on each machine. Comparing absolute times across hosts cannot
isolate the effect of the instruction set.

## Inputs

| Label | Display size | HEVC layout | Source |
|---|---:|---|---|
| flat-64 | 64 × 64 | Single picture | heic-rs |
| gradient-512 | 512 × 512 | Single picture | heic-rs |
| checker-1024 | 1024 × 1024 | 4 tiles | heic-rs |
| photo-2048 | 2048 × 1536 | 12 tiles | heic-rs |
| grid-12mp | 4032 × 3024 | 48 tiles | heic.fyi |
| grid-48mp | 8064 × 6048 | 192 tiles | heic.fyi |
| iPhone 24 MP | 5712 × 4284 | 45 tiles | iPhone 17 Pro Max |
| iPhone 48 MP | 8064 × 6048 | 54 tiles | iPhone 16 Pro Max |

The first four inputs are the [heic-rs benchmark fixtures](https://github.com/tbraun96/heic-rs/tree/6d22e9208ec35399cf1e886fc9be9fe99ed222d2/tests/fixtures).
The next two come from [heic.fyi](https://heic.fyi/heic-sample-files).
The [manifest](samples.csv) pins all six by size and SHA-256. All timings were
measured here. The two photos are the publicly available P01 and P09 files from
the [phone study](../../docs/heic-bt2020.zh-CN.md). Each host fetched and verified
the same input bytes. We publish the photo measurements without redistributing
the files, metadata or download locations. The two 48 MP inputs have the same
dimensions but different tile layouts and image content.

## How to read the results

Each timing starts with the HEIC file in memory and ends when the primary
image's RGB8 pixels are available. It includes container parsing, HEVC decode, tile
assembly, color conversion and applicable transforms. It excludes process startup,
file I/O, library initialization and pixel export. The [C++ worker](reference.cc)
stops once the strided RGB plane is available. The [Rust worker](main.rs) returns
contiguous RGB. No gain map, HDR composition, thumbnail or animation is requested.

- Before timing, the [driver](perf.py) compares the decoded dimensions and every visible
  RGB byte for all three builds. It also compares each grid across CPU budgets.
- One logical CPU disables tile parallelism. Two logical CPUs allow two tiles at a
  time with one decoding thread per tile. All three builds use the same CPU affinity.
  On both hosts libheif-rs runs each single-threaded still or tile on the caller,
  avoiding a separate one-worker pool per picture. The upstream settings are unchanged.
  Only grids run at both budgets.
- Each file, build and budget gets two warmups, then 12 measured decodes in fresh
  processes. The six possible execution orders of the three builds each run twice.
  Across both hosts that is 1,008 timed decodes. Tiny inputs are particularly
  sensitive to scheduling, allocator and shared-library overhead.
- Time is the median of 12 wall-clock measurements. Peak memory is the largest
  Linux `ru_maxrss` from [wait4](../heic-iso/src/rss.c) across those processes.
  It counts input, libraries, decoder, working buffers and final pixels. The small
  launcher keeps the Python driver's memory out of the measured process.
- Speedup is baseline time divided by candidate time. RSS change is candidate
  peak divided by baseline peak, minus one. The README groups use geometric
  means of the individual ratios before subtracting one for RSS. A negative
  percentage indicates a reduction. Results describe these inputs and machines.

## How many files met both targets?

We applied the [project targets](../../README.md#direction) to each file using
unrounded measurements. The last column counts files where the same build took
at most half the baseline time and used at most 70% of the baseline peak RSS.
Single-CPU and two-CPU rows overlap because both include the six grids.

<!-- heic-targets:start -->
| Host | CPUs | Build | Files | ≥2× speedup | ≥30% less RSS | Both |
|---|---:|---|---:|---:|---:|---:|
| ARM64 | 1 | Same codec | 8 | 0 | 4 | 0 |
| ARM64 | 1 | Rust codec | 8 | 8 | 8 | 8 |
| ARM64 | 2 | Same codec | 6 | 0 | 4 | 0 |
| ARM64 | 2 | Rust codec | 6 | 6 | 6 | 6 |
| x86-64 | 1 | Same codec | 8 | 1 | 4 | 0 |
| x86-64 | 1 | Rust codec | 8 | 8 | 8 | 8 |
| x86-64 | 2 | Same codec | 6 | 1 | 3 | 0 |
| x86-64 | 2 | Rust codec | 6 | 6 | 6 | 6 |
<!-- heic-targets:end -->

The Rust codec combination met both thresholds in all 28 cases. With upstream
libde265, no case met both. The smallest memory margin was on x86-64 with
two CPUs for `checker-1024`, where the Rust combination saved 30.5%.

The [earlier iPhone measurements](../../docs/iphone-heic.zh-CN.md) used a
different machine, sample set, Rust toolchain and parallel CPU budget.
Those figures are separate from this comparison.

## Per-file results

Values in the three build columns are **median milliseconds / peak MiB**.
The three builds produced identical visible pixels in all 28 comparisons.
The RGB8 digests also matched between machines for all 14 file and CPU pairs.
[Download the summary CSV](rgb8.csv) for unrounded nanosecond medians and KiB peaks.

Separately, we replayed the [106-file correctness suite](../../docs/heic-public.zh-CN.md)
locally with both HEVC decoders. Each run reproduced all 207 recorded outcomes,
including the rejection controls. All 101 still-image comparisons at source bit
depth were pixel-exact. These inputs do not all have timing measurements.

<!-- heic-rgb8:start -->
### ARM64 on 1 CPU

| Input | Baseline | Same codec | Speedup | RSS change | Rust codec | Speedup | RSS change |
|---|---:|---:|---:|---:|---:|---:|---:|
| flat-64 | 0.496 / 5.73 | 0.254 / 4.54 | 1.95× | −20.9% | 0.169 / 3.29 | 2.93× | −42.7% |
| gradient-512 | 7.667 / 7.07 | 6.102 / 5.66 | 1.26× | −20.0% | 2.678 / 4.29 | 2.86× | −39.4% |
| checker-1024 | 14.121 / 11.10 | 9.260 / 8.27 | 1.52× | −25.5% | 4.454 / 6.55 | 3.17× | −41.0% |
| photo-2048 | 79.918 / 19.93 | 64.769 / 14.36 | 1.23× | −27.9% | 31.662 / 12.62 | 2.52× | −36.7% |
| grid-12mp | 319.754 / 59.68 | 259.422 / 40.98 | 1.23× | −31.3% | 89.507 / 39.25 | 3.57× | −34.2% |
| grid-48mp | 2248.253 / 227.23 | 1990.917 / 150.75 | 1.13× | −33.7% | 696.247 / 149.04 | 3.23× | −34.4% |
| iPhone 24 MP | 1171.373 / 117.09 | 1056.811 / 79.06 | 1.11× | −32.5% | 338.337 / 76.82 | 3.46× | −34.4% |
| iPhone 48 MP | 2509.809 / 226.13 | 2269.280 / 152.60 | 1.11× | −32.5% | 670.773 / 149.87 | 3.74× | −33.7% |

### ARM64 on 2 CPUs

| Input | Baseline | Same codec | Speedup | RSS change | Rust codec | Speedup | RSS change |
|---|---:|---:|---:|---:|---:|---:|---:|
| checker-1024 | 11.456 / 11.42 | 5.806 / 8.97 | 1.97× | −21.5% | 3.410 / 7.16 | 3.36× | −37.3% |
| photo-2048 | 52.922 / 21.21 | 34.706 / 15.27 | 1.52× | −28.0% | 18.648 / 13.22 | 2.84× | −37.7% |
| grid-12mp | 209.104 / 60.64 | 138.100 / 41.86 | 1.51× | −31.0% | 54.014 / 39.89 | 3.87× | −34.2% |
| grid-48mp | 1327.382 / 228.79 | 1041.491 / 151.80 | 1.27× | −33.6% | 386.292 / 149.66 | 3.44× | −34.6% |
| iPhone 24 MP | 685.229 / 120.07 | 555.560 / 81.04 | 1.23× | −32.5% | 188.025 / 77.96 | 3.64× | −35.1% |
| iPhone 48 MP | 1431.702 / 227.88 | 1180.807 / 155.95 | 1.21× | −31.6% | 372.066 / 151.57 | 3.85× | −33.5% |

### x86-64 on 1 CPU

| Input | Baseline | Same codec | Speedup | RSS change | Rust codec | Speedup | RSS change |
|---|---:|---:|---:|---:|---:|---:|---:|
| flat-64 | 0.442 / 7.22 | 0.186 / 6.17 | 2.37× | −14.5% | 0.152 / 4.79 | 2.92× | −33.7% |
| gradient-512 | 3.107 / 8.32 | 2.043 / 6.73 | 1.52× | −19.2% | 1.305 / 5.73 | 2.38× | −31.1% |
| checker-1024 | 8.890 / 12.37 | 4.811 / 9.77 | 1.85× | −21.0% | 2.674 / 8.10 | 3.32× | −34.5% |
| photo-2048 | 36.171 / 21.24 | 25.034 / 15.83 | 1.44× | −25.5% | 14.338 / 14.14 | 2.52× | −33.4% |
| grid-12mp | 185.153 / 61.17 | 130.999 / 42.36 | 1.41× | −30.7% | 46.561 / 40.85 | 3.98× | −33.2% |
| grid-48mp | 1341.925 / 228.71 | 1121.302 / 152.24 | 1.20× | −33.4% | 454.978 / 150.55 | 2.95× | −34.2% |
| iPhone 24 MP | 489.858 / 118.55 | 392.912 / 80.55 | 1.25× | −32.1% | 180.877 / 78.41 | 2.71× | −33.9% |
| iPhone 48 MP | 996.314 / 227.52 | 766.445 / 154.02 | 1.30× | −32.3% | 357.765 / 151.34 | 2.78× | −33.5% |

### x86-64 on 2 CPUs

| Input | Baseline | Same codec | Speedup | RSS change | Rust codec | Speedup | RSS change |
|---|---:|---:|---:|---:|---:|---:|---:|
| checker-1024 | 6.850 / 12.60 | 3.232 / 10.56 | 2.12× | −16.2% | 2.272 / 8.76 | 3.01× | −30.5% |
| photo-2048 | 25.814 / 21.48 | 13.276 / 16.60 | 1.94× | −22.7% | 8.428 / 14.89 | 3.06× | −30.7% |
| grid-12mp | 123.838 / 61.61 | 64.635 / 43.43 | 1.92× | −29.5% | 24.204 / 41.60 | 5.12× | −32.5% |
| grid-48mp | 775.580 / 229.23 | 556.455 / 153.27 | 1.39× | −33.1% | 230.684 / 151.37 | 3.36× | −34.0% |
| iPhone 24 MP | 302.444 / 121.02 | 198.316 / 82.17 | 1.53× | −32.1% | 93.122 / 79.73 | 3.25× | −34.1% |
| iPhone 48 MP | 595.617 / 228.40 | 395.052 / 157.25 | 1.51× | −31.2% | 181.622 / 153.11 | 3.28× | −33.0% |
<!-- heic-rgb8:end -->

## Where does the time go on x86-64?

The largest improvement came from work outside the HEVC decoder. On the
48 MP iPhone photo, this part fell from **401.656 to 15.215 ms** on one CPU.
HEVC calls took 345.836 ms before and 341.970 ms after the change. They now
account for **95.8%** of decoding time in the instrumented build.

Across the six grids the [previous comparison](https://github.com/lgdu/libheif-rs/blob/a528d2e1f7fbf8efe593b2f622cd6a4638d036ae/benchmarks/heic-public/rgb8.csv)
showed 1.18× on one CPU and 1.42× on two CPUs with libde265-rs. The new
figures are **3.01× and 3.45×**. Keeping upstream libde265 also improved
both ratios, from 0.78× to 1.39× and from 0.97× to 1.71×. Each figure
uses the upstream baseline from its own run.

The [paired profile](rgb8-x86.csv) compares [424883f](https://github.com/lgdu/libheif-rs/tree/424883f2aa7150b26820de4e06a39c3e94e1fc12)
and [1e2ddeb](https://github.com/lgdu/libheif-rs/tree/1e2ddeb67ab1e6cba21118758a2050f8caa21a93)
using the same v0.1.2 SDK. The newer build keeps the RGB shuffles inside an AVX2
function, writes eligible full-range I420 tiles directly into their RGB8 canvas,
and lets the tile threads populate large output buffers as they go.
It also validates explicit zero rotations without copying the image. For
medium-sized even-dimension full-range I420 stills on Linux x86-64, the
first half of the output allocation holds pairs of YUV rows. The decoder
releases its planes before libheif-rs expands those pairs into RGB8.

We measured the two versions separately from scoring. For each input we verified
the RGB digest of each instrumented build, warmed up twice, then alternated the
order of the two builds over 12 rounds on the same logical CPU. These additional
192 decodes are excluded from the time and RSS tables above.

`codec` sums the [timed HEVC calls](../../crates/heif-heic/src/native.rs) including
setup, submission, decode, picture access and release. `other` subtracts that sum
from the elapsed time **within each run**. It includes parsing, validation, pixel
conversion, output writes and timer overhead. CSV values are independent medians
in nanoseconds, so components may not add up exactly. Calls overlap on parallel
tiles. We only use this subtraction on one CPU.

[逐图瓶颈分析和 2× 预算](../../docs/heic-rgb8-x86.zh-CN.md)

## Reproduce the comparison

Use a fresh checkout on x86-64 or little-endian ARM64 Linux with glibc 2.34+,
Bash, GCC and G++, CMake 3.16.3 or newer, Make, curl, tar, xz, Python 3.10+ and
the Rust 1.85.0 toolchain. The [build script](build-perf.sh) downloads the pinned
releases into a new `target/heic-public/stack` directory. It builds upstream
shared libraries in Release mode with SIMD, built-in HEVC decoding and parallel
tile support, then builds the Rust worker with `cargo build --release`. The SDK
stays in the local stack directory. System libraries are left untouched.

```sh
export RUSTUP_TOOLCHAIN=1.85.0
bash benchmarks/heic-public/build-perf.sh
python3 benchmarks/heic-public/perf.py --download --output target/rgb8.json
python3 benchmarks/heic-public/perf_report.py --summarize target/rgb8.json
```

The default run measures the six pinned fixtures. Only the four tiled fixtures
also run on two CPUs. Reuse the cache by omitting `--download`. Pass `--cpus 0,1`
to select specific logical CPUs or `--extra /path/to/first.heic /path/to/second.heic`
to append opaque HEIC files. Reproducing the phone rows requires the same two originals.
Additional files are labeled `extra-1`, `extra-2` and so on. Use `--verify-only`
with a separate output path to skip timing. Keep the resulting JSON local.

To refresh the report, pass the two JSON paths together to `--summarize`. Verify
that the additional files are P01 and P09 in that order and that the RGB digests
match across hosts. Replace `extra-1` and `extra-2` in the summary with
`iPhone 24 MP` and `iPhone 48 MP`, then save the reviewed CSV as
`benchmarks/heic-public/rgb8.csv`. Rebuild the README highlights, tables and
charts from this file and verify them offline.

```sh
python3 benchmarks/heic-public/perf_report.py --write
python3 benchmarks/heic-public/perf_report.py --check
python3 -m unittest discover -s benchmarks/heic-public -v
```

### Repeat the optional x86-64 profile

After building the reference stack above, use a full Git checkout containing the
previous revision. The following Bash commands reuse the downloaded inputs and
the same Rust toolchain. Append the same `--extra` paths to the `perf.py` command
to include your local images.

```sh
export RUSTUP_TOOLCHAIN=1.85.0
stack="$PWD/target/heic-public/stack"
export PATH="$stack/pkgconf/bin:$PATH"
export PKG_CONFIG_PATH="$stack/native/lib/pkgconfig"
export LIBRARY_PATH="$stack/native/lib"
profile=$(mktemp -d "$PWD/target/rgb8-profile.XXXXXXXX")
mkdir "$profile/previous"
git archive 424883f2aa7150b26820de4e06a39c3e94e1fc12 | tar -x -C "$profile/previous"
for version in before after; do
  tree="$PWD"
  if [ "$version" = before ]; then tree="$profile/previous"; fi
  cargo build --manifest-path "$tree/Cargo.toml" --locked --offline --release \
    -p heif-heic --features bench --example heic-worker --target-dir "$profile/$version"
done
python3 benchmarks/heic-public/perf.py --output "$profile/run.json" --profile-pair \
  "$profile/before/release/examples/heic-worker" "$profile/after/release/examples/heic-worker"
python3 benchmarks/heic-public/perf_report.py --profile "$profile/run.json"
```

When refreshing the published comparison, apply the same two reviewed labels
to the profile and save it as `benchmarks/heic-public/rgb8-x86.csv` before
running `--write`. The renderer also checks the Chinese diagnostic table.
