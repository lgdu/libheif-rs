# HEIC to RGB8 on ARM64 and x86-64

This is the end-to-end decode comparison in the [project README](../../README.md#heic-decode-performance).
The [public compatibility suite](../../docs/heic-public.zh-CN.md), [animation checks](../../docs/heic-seek.zh-CN.md)
and [core-only measurements](../../docs/benchmarks.zh-CN.md) answer separate questions.

## What changed between the three builds?

| Name in the tables | Container, scheduling and pixels | HEVC decoder |
|---|---|---|
| Baseline | [libheif 1.23.7](https://github.com/strukturag/libheif/releases/tag/v1.23.7) | [libde265 1.1.3](https://github.com/strukturag/libde265/releases/tag/v1.1.3) |
| Same codec | [libheif-rs 424883f](https://github.com/lgdu/libheif-rs/tree/424883f2aa7150b26820de4e06a39c3e94e1fc12) | libde265 1.1.3 |
| Rust codec | libheif-rs 424883f | [libde265-rs v0.1.2](https://github.com/lgdu/libde265-rs/releases/tag/v0.1.2) |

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
  time with one codec thread per tile. Both implementations use the same CPU affinity.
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
| ARM64 | 1 | Rust codec | 8 | 7 | 8 | 7 |
| ARM64 | 2 | Same codec | 6 | 0 | 3 | 0 |
| ARM64 | 2 | Rust codec | 6 | 6 | 6 | 6 |
| x86-64 | 1 | Same codec | 8 | 0 | 3 | 0 |
| x86-64 | 1 | Rust codec | 8 | 0 | 6 | 0 |
| x86-64 | 2 | Same codec | 6 | 0 | 2 | 0 |
| x86-64 | 2 | Rust codec | 6 | 0 | 5 | 0 |
<!-- heic-targets:end -->

On ARM64, libheif-rs with the Rust decoder met both targets on every grid
at both CPU budgets. The only miss was `flat-64` on one CPU. Its time fell
from 0.505 ms to 0.327 ms, a 1.55× speedup.

On x86-64 the Rust decoder improved time on every two-CPU grid, with
`grid-48mp` the fastest relative to the baseline at 1.70×. On one CPU,
`gradient-512`, `checker-1024` and `photo-2048` took longer than the baseline.
The two-CPU iPhone results also show why the decoder choice matters. Keeping
libde265 saved memory but took longer on both photos, while switching both
libraries reduced time and memory on each. No x86-64 file reached 2×.

The [earlier iPhone measurements](../../docs/iphone-heic.zh-CN.md) used a
different machine, sample set, Rust toolchain and parallel CPU budget.
Those figures are separate from this comparison.

## Per-file results

Values in the three build columns are **median milliseconds / peak MiB**.
The three builds produced identical visible pixels in all 28 comparisons.
The RGB8 digests also matched between machines for all 14 file and CPU pairs.
[Download the summary CSV](rgb8.csv) for unrounded nanosecond medians and KiB peaks.

<!-- heic-rgb8:start -->
### ARM64 on 1 CPU

| Input | Baseline | Same codec | Speedup | RSS change | Rust codec | Speedup | RSS change |
|---|---:|---:|---:|---:|---:|---:|---:|
| flat-64 | 0.505 / 5.73 | 0.419 / 4.84 | 1.21× | −15.5% | 0.327 / 3.41 | 1.55× | −40.5% |
| gradient-512 | 7.637 / 7.07 | 7.004 / 5.91 | 1.09× | −16.4% | 3.256 / 4.57 | 2.35× | −35.3% |
| checker-1024 | 13.964 / 11.11 | 9.708 / 8.59 | 1.44× | −22.7% | 4.617 / 6.70 | 3.02× | −39.7% |
| photo-2048 | 80.548 / 19.93 | 68.063 / 14.85 | 1.18× | −25.5% | 33.035 / 12.76 | 2.44× | −36.0% |
| grid-12mp | 325.371 / 59.68 | 275.640 / 41.31 | 1.18× | −30.8% | 95.992 / 39.39 | 3.39× | −34.0% |
| grid-48mp | 2262.043 / 227.23 | 2059.634 / 151.04 | 1.10× | −33.5% | 727.129 / 149.18 | 3.11× | −34.3% |
| iPhone 24 MP | 1176.587 / 117.09 | 1098.439 / 79.61 | 1.07× | −32.0% | 347.485 / 77.09 | 3.39× | −34.2% |
| iPhone 48 MP | 2524.271 / 226.13 | 2343.848 / 153.54 | 1.08× | −32.1% | 685.980 / 150.01 | 3.68× | −33.7% |

### ARM64 on 2 CPUs

| Input | Baseline | Same codec | Speedup | RSS change | Rust codec | Speedup | RSS change |
|---|---:|---:|---:|---:|---:|---:|---:|
| checker-1024 | 11.830 / 11.42 | 7.054 / 10.00 | 1.68× | −12.5% | 3.537 / 7.31 | 3.35× | −36.0% |
| photo-2048 | 56.661 / 20.24 | 38.312 / 16.28 | 1.48× | −19.6% | 19.531 / 13.38 | 2.90× | −33.9% |
| grid-12mp | 205.878 / 60.35 | 146.227 / 42.67 | 1.41× | −29.3% | 57.917 / 40.08 | 3.55× | −33.6% |
| grid-48mp | 1325.303 / 229.56 | 1076.205 / 152.45 | 1.23× | −33.6% | 402.116 / 149.81 | 3.30× | −34.7% |
| iPhone 24 MP | 679.815 / 119.93 | 572.240 / 82.61 | 1.19× | −31.1% | 193.164 / 78.11 | 3.52× | −34.9% |
| iPhone 48 MP | 1430.953 / 226.89 | 1227.256 / 158.03 | 1.17× | −30.3% | 376.640 / 151.73 | 3.80× | −33.1% |

### x86-64 on 1 CPU

| Input | Baseline | Same codec | Speedup | RSS change | Rust codec | Speedup | RSS change |
|---|---:|---:|---:|---:|---:|---:|---:|
| flat-64 | 0.438 / 7.16 | 0.408 / 6.37 | 1.07× | −11.1% | 0.292 / 5.08 | 1.50× | −29.1% |
| gradient-512 | 3.051 / 8.33 | 4.663 / 7.55 | 0.65× | −9.3% | 3.601 / 6.27 | 0.85× | −24.7% |
| checker-1024 | 8.304 / 12.38 | 12.469 / 10.20 | 0.67× | −17.7% | 10.186 / 8.45 | 0.82× | −31.8% |
| photo-2048 | 35.778 / 21.31 | 48.174 / 16.52 | 0.74× | −22.5% | 36.582 / 14.53 | 0.98× | −31.8% |
| grid-12mp | 184.825 / 61.18 | 235.196 / 43.02 | 0.79× | −29.7% | 144.602 / 41.15 | 1.28× | −32.7% |
| grid-48mp | 1338.924 / 228.72 | 1539.970 / 152.72 | 0.87× | −33.2% | 853.633 / 150.88 | 1.57× | −34.0% |
| iPhone 24 MP | 484.657 / 118.49 | 607.318 / 81.27 | 0.80× | −31.4% | 375.899 / 78.89 | 1.29× | −33.4% |
| iPhone 48 MP | 986.781 / 227.52 | 1203.221 / 155.19 | 0.82× | −31.8% | 743.790 / 151.70 | 1.33× | −33.3% |

### x86-64 on 2 CPUs

| Input | Baseline | Same codec | Speedup | RSS change | Rust codec | Speedup | RSS change |
|---|---:|---:|---:|---:|---:|---:|---:|
| checker-1024 | 6.875 / 12.66 | 7.312 / 11.32 | 0.94× | −10.5% | 5.994 / 8.88 | 1.15× | −29.8% |
| photo-2048 | 26.159 / 21.61 | 25.899 / 17.85 | 1.01× | −17.4% | 20.490 / 14.96 | 1.28× | −30.8% |
| grid-12mp | 123.638 / 61.85 | 123.404 / 44.17 | 1.00× | −28.6% | 79.466 / 41.73 | 1.56× | −32.5% |
| grid-48mp | 776.158 / 229.43 | 797.485 / 154.04 | 0.97× | −32.9% | 456.179 / 151.40 | 1.70× | −34.0% |
| iPhone 24 MP | 298.723 / 121.09 | 320.743 / 84.07 | 0.93× | −30.6% | 204.866 / 79.69 | 1.46× | −34.2% |
| iPhone 48 MP | 589.640 / 228.24 | 627.402 / 160.26 | 0.94× | −29.8% | 401.137 / 153.31 | 1.47× | −32.8% |
<!-- heic-rgb8:end -->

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
