# HEIC to RGB8 on ARM64 and x86-64

The first tables cover the [earlier HEIC comparison](../../docs/guide/performance.md#earlier-heic-comparison-at-5e09f76).
See the [latest results and methodology](../../docs/guide/performance.md#heic-decode-performance) for the measurements on the project home page.
The [public compatibility suite](../../docs/heic-public.zh-CN.md), [animation seeks](../../docs/heic-seek.zh-CN.md),
[B-picture and edit checks](../../docs/heic-reorder.zh-CN.md)
and [core-only measurements](../../docs/benchmarks.zh-CN.md) answer separate questions.

## Inspect the P20 comparisons

```sh
python3 benchmarks/heic-public/view_p20.py --output target/p20.html
```

Open the resulting HTML locally. The file embeds the recorded scores and
needs no network connection. Select a platform, CPU budget or sample to
compare time outside the codec, peak process RSS and full decode time.
Only library time and peak RSS determine the verdict. The process retains
the input, decoder and complete output for the RSS measurement.

The default view shows the Rust API for HEIC with libde265-rs, opaque AVIF
and AVIF HDR. Separate views cover the same-decoder HEIC control, the
fixed-bitstream HDR cross-check and applications calling the C ABI.
Choose an HEIC row in either Rust view to see three measurements side
by side. The first two use the same libde265 release with the original
and Rust libraries. The third uses libheif-rs with libde265-rs. The
report checks that the inputs, pixels, CPU budgets and reference trials
match before pairing the results. The change between the two Rust
measurements includes the effects of the decoder on the whole process.

The [C11](reference_rgb.c) and [C++](reference.cc) clients each run an
eight-image control and the 14 opaque images from the Rust tests. Select
an SDK row to see how the other application performed on the same input.
Both applications use the same library binaries and CPU budgets. Each
process keeps its actual dependencies, including the C++ runtime when
loaded. The two applications have separate scores.
Sort by the peak shortfall to see the extra KiB each group would need to
save. Select a point or use the memory button in a C client row to compare
the two processes at six checkpoints from entry to pixel availability.
These snapshots come from separate diagnostic runs. The bars show RSS by
mapping, including all heap and stack pages in the anonymous category.
The pass counts use only the measured full-process peaks.
Use the following command to verify the archived client measurements,
including the raw SDK timing pairs, before exploring them.

```sh
python3 benchmarks/c-api/p20_dynamic_report.py docs/p20/perf --snapshot
```

The [Linux SDK workflow](../../.github/workflows/release-sdk.yml) accepts
`profile_images` for both C++ input sets and `profile_c11` for the C11 sets.
Both switches default to off. On a local Ubuntu 24.04 build, prepare the
reference and public inputs as in the workflow, then run
`PROFILE_SDK_IMAGES=true PROFILE_SDK_C11=true bash tools/release/check-linux.sh "$archive"`.
The C11 worker checks that only the upstream provider loads libstdc++.
All clients verify the input digest, decoded dimensions and visible RGB8
bytes. Snapshot verification compares both providers, both HEVC binaries,
the static archive and dav1d by SHA-256 across the application types.

For your own [Apple HDR report](../heic-hdr/README.md), add
`--photos /path/to/report/decode.csv --photo-revision "$commit"` to the
viewer command. Use the full 40-character Git revision that built the workers.
The local view displays the anonymous photo IDs alongside the measurements.

See [HEIC](../../docs/p204-heic.zh-CN.md), [opaque AVIF](../../docs/p204-perf.zh-CN.md)
and [AVIF HDR](../../docs/p204-hdr.zh-CN.md) for the precise timing boundaries
and how to reproduce a panel.

Run `cargo fetch --locked --manifest-path benchmarks/heic-public/Cargo.toml`
from the repository root before the first offline benchmark build. This also
caches the pinned sharpyuv-rs source. Existing offline snapshots vendor it.

## What changed between the three builds?

| Name in the tables | Container, scheduling and pixels | HEVC decoder |
|---|---|---|
| Baseline | [libheif 1.23.7](https://github.com/strukturag/libheif/releases/tag/v1.23.7) | [libde265 1.1.3](https://github.com/strukturag/libde265/releases/tag/v1.1.3) |
| Same codec | [libheif-rs 5e09f76](https://github.com/lgdu/libheif-rs/tree/5e09f76fa30a2f3c2d0bcc9c40fc479d10a29a8b) | libde265 1.1.3 |
| Rust codec | libheif-rs 5e09f76 | [libde265-rs v0.1.2](https://github.com/lgdu/libde265-rs/releases/tag/v0.1.2) |

Both Rust columns use the same executable. The driver checks which shared objects
the dynamic loader resolves before and after the run. The middle comparison isolates
the effect of replacing libheif while keeping the decoder. The last changes both
libraries. Every speedup and RSS change uses the **baseline on the same host, file
and CPU budget**.

## Machines and release verification

Both self-hosted Linux machines ran the same benchmark on 2026-12-26. Each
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
  peak divided by baseline peak, minus one. The summary tables use geometric
  means of the individual ratios before subtracting one for RSS. A negative
  percentage indicates a reduction. Results describe these inputs and machines.

## How many files met both targets?

We applied the [project targets](../../docs/guide/performance.md#direction) to each file using
unrounded measurements. The last column counts files where the same build took
at most half the baseline time and used at most 70% of the baseline peak RSS.
Single-CPU and two-CPU rows overlap because both include the six grids.

<!-- heic-targets:start -->
| Host | CPUs | Build | Files | ≥2× speedup | ≥30% less RSS | Both |
|---|---:|---|---:|---:|---:|---:|
| ARM64 | 1 | Same codec | 8 | 0 | 4 | 0 |
| ARM64 | 1 | Rust codec | 8 | 8 | 8 | 8 |
| ARM64 | 2 | Same codec | 6 | 1 | 4 | 0 |
| ARM64 | 2 | Rust codec | 6 | 6 | 6 | 6 |
| x86-64 | 1 | Same codec | 8 | 1 | 4 | 0 |
| x86-64 | 1 | Rust codec | 8 | 8 | 8 | 8 |
| x86-64 | 2 | Same codec | 6 | 1 | 3 | 0 |
| x86-64 | 2 | Rust codec | 6 | 6 | 5 | 5 |
<!-- heic-targets:end -->

The Rust codec combination met both thresholds in 27 of 28 cases. On two
x86-64 CPUs, `checker-1024` reached 3.02× speed, with peak RSS of 9,072 KiB
against 12,852 KiB upstream, a 29.4% reduction. The
[previous run](rgb8-1e2ddeb.csv) saved 30.5% on this case. With upstream
libde265, no case met both. See the [P13 release checks](../../docs/release.zh-CN.md)
for separate results using the C ABI.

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
| flat-64 | 0.467 / 5.73 | 0.234 / 4.66 | 1.99× | −18.7% | 0.159 / 3.41 | 2.95× | −40.5% |
| gradient-512 | 7.457 / 7.07 | 5.960 / 5.79 | 1.25× | −18.1% | 2.591 / 4.41 | 2.88× | −37.6% |
| checker-1024 | 13.945 / 11.11 | 9.074 / 8.40 | 1.54× | −24.4% | 4.273 / 6.69 | 3.26× | −39.8% |
| photo-2048 | 79.078 / 19.93 | 63.972 / 14.49 | 1.24× | −27.3% | 31.550 / 12.75 | 2.51× | −36.0% |
| grid-12mp | 320.024 / 59.68 | 258.316 / 41.10 | 1.24× | −31.1% | 89.326 / 39.39 | 3.58× | −34.0% |
| grid-48mp | 2239.906 / 227.23 | 1986.852 / 150.90 | 1.13× | −33.6% | 692.425 / 149.19 | 3.23× | −34.3% |
| iPhone 24 MP | 1173.810 / 117.09 | 1057.996 / 79.20 | 1.11× | −32.4% | 338.273 / 77.04 | 3.47× | −34.2% |
| iPhone 48 MP | 2516.555 / 226.13 | 2276.196 / 152.73 | 1.11× | −32.5% | 673.166 / 150.01 | 3.74× | −33.7% |

### ARM64 on 2 CPUs

| Input | Baseline | Same codec | Speedup | RSS change | Rust codec | Speedup | RSS change |
|---|---:|---:|---:|---:|---:|---:|---:|
| checker-1024 | 11.143 / 11.45 | 5.391 / 9.09 | 2.07× | −20.5% | 3.185 / 7.29 | 3.50× | −36.3% |
| photo-2048 | 51.956 / 21.40 | 33.884 / 15.31 | 1.53× | −28.5% | 18.392 / 13.35 | 2.82× | −37.6% |
| grid-12mp | 206.109 / 60.44 | 136.188 / 42.00 | 1.51× | −30.5% | 52.817 / 40.03 | 3.90× | −33.8% |
| grid-48mp | 1310.332 / 228.77 | 1028.705 / 151.97 | 1.27× | −33.6% | 381.770 / 149.87 | 3.43× | −34.5% |
| iPhone 24 MP | 676.616 / 120.09 | 553.105 / 81.30 | 1.22× | −32.3% | 187.772 / 78.09 | 3.60× | −35.0% |
| iPhone 48 MP | 1425.684 / 228.24 | 1184.071 / 156.11 | 1.20× | −31.6% | 368.942 / 151.71 | 3.86× | −33.5% |

### x86-64 on 1 CPU

| Input | Baseline | Same codec | Speedup | RSS change | Rust codec | Speedup | RSS change |
|---|---:|---:|---:|---:|---:|---:|---:|
| flat-64 | 0.432 / 7.22 | 0.189 / 6.20 | 2.29× | −14.2% | 0.160 / 4.89 | 2.70× | −32.3% |
| gradient-512 | 3.144 / 8.30 | 2.028 / 6.74 | 1.55× | −18.8% | 1.310 / 5.59 | 2.40× | −32.7% |
| checker-1024 | 8.892 / 12.36 | 4.827 / 9.84 | 1.84× | −20.4% | 2.697 / 8.17 | 3.30× | −33.9% |
| photo-2048 | 35.813 / 21.23 | 24.741 / 15.82 | 1.45× | −25.5% | 14.384 / 14.24 | 2.49× | −32.9% |
| grid-12mp | 184.441 / 61.15 | 130.733 / 42.45 | 1.41× | −30.6% | 46.553 / 40.91 | 3.96× | −33.1% |
| grid-48mp | 1337.474 / 228.70 | 1116.115 / 152.26 | 1.20× | −33.4% | 454.502 / 150.61 | 2.94× | −34.1% |
| iPhone 24 MP | 485.453 / 118.47 | 388.849 / 80.61 | 1.25× | −32.0% | 180.321 / 78.47 | 2.69× | −33.8% |
| iPhone 48 MP | 985.325 / 227.48 | 756.330 / 154.14 | 1.30× | −32.2% | 355.902 / 151.43 | 2.77× | −33.4% |

### x86-64 on 2 CPUs

| Input | Baseline | Same codec | Speedup | RSS change | Rust codec | Speedup | RSS change |
|---|---:|---:|---:|---:|---:|---:|---:|
| checker-1024 | 6.840 / 12.55 | 3.213 / 10.63 | 2.13× | −15.3% | 2.263 / 8.86 | 3.02× | −29.4% |
| photo-2048 | 25.536 / 21.80 | 13.007 / 16.66 | 1.96× | −23.6% | 8.456 / 14.95 | 3.02× | −31.4% |
| grid-12mp | 123.298 / 61.64 | 64.578 / 43.46 | 1.91× | −29.5% | 24.271 / 41.60 | 5.08× | −32.5% |
| grid-48mp | 772.512 / 229.45 | 554.244 / 153.36 | 1.39× | −33.2% | 230.467 / 151.40 | 3.35× | −34.0% |
| iPhone 24 MP | 295.219 / 121.13 | 195.932 / 82.34 | 1.51× | −32.0% | 92.700 / 79.77 | 3.18× | −34.1% |
| iPhone 48 MP | 592.546 / 227.94 | 390.401 / 157.27 | 1.52× | −31.0% | 180.565 / 153.24 | 3.28× | −32.8% |
<!-- heic-rgb8:end -->

## Where did the earlier x86-64 optimization save time?

The following profile and timing budgets refer to the [December 24 run](rgb8-1e2ddeb.csv).

The largest improvement came from work outside the HEVC decoder. On the
48 MP iPhone photo, this part fell from **401.656 to 15.215 ms** on one CPU.
HEVC calls took 345.836 ms before and 341.970 ms after the change. They now
account for **95.8%** of decoding time in the instrumented build.

Across the six grids the [previous comparison](https://github.com/lgdu/libheif-rs/blob/a528d2e1f7fbf8efe593b2f622cd6a4638d036ae/benchmarks/heic-public/rgb8.csv)
showed 1.18× on one CPU and 1.42× on two CPUs with libde265-rs. The December 24
figures were **3.01× and 3.45×**. Keeping upstream libde265 also improved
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
`benchmarks/heic-public/rgb8.csv`. Rebuild the historical highlights, tables and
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

## P13 acceptance

The [Linux review](../../docs/p13-final.zh-CN.md) adds two HEIC grids and four AVIF inputs
to the earlier HEIC panel. Both AVIF workers resolve the same dav1d library.
The reference build disables floating-point contraction for pixel comparisons.
See [the exact extra inputs](holdout.py) and [the measured trials](../../docs/p13-trials.csv).

Use a fresh checkout of the candidate on each Linux host with two available logical CPUs.
Follow the build requirements above and set `PHONE24` and `PHONE48` to the two local phone
inputs described above. The two phone images are not distributed with the project.
For a different corpus, keep your measurements separate from the published results.

```sh
P13_AVIF=1 JOBS=2 bash benchmarks/heic-public/build-perf.sh
data="$PWD/target/heic-public/data"
mkdir -p "$data"
python3 benchmarks/heic-public/holdout.py "$data"
python3 benchmarks/heic-public/perf.py --data "$data" --download \
  --extra "$PHONE24" "$PHONE48" "$data/pug.heic" "$data/image_large.heic" \
  --output "$data/measurements.json"
python3 benchmarks/heic-public/holdout.py "$data" --append "$data/measurements.json"
python3 - "$data/measurements.json" <<'PY'
import json, pathlib, subprocess, sys
p = pathlib.Path(sys.argv[1])
result = json.loads(p.read_text())
result["commit"] = subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip()
p.write_text(json.dumps(result, indent=2))
PY
```

Keep both JSON files locally. Pass them to the [paired report script](p13_report.py).

```sh
python3 benchmarks/heic-public/p13_report.py \
  "$ARM64_REPORT" "$X86_64_REPORT" --output target/paired
```

The report requires both architectures, the same commit, official HEVC SDK digests,
matching image geometry and RGB digests, and 12 samples for every worker and CPU budget.
The original `perf_report.py` renders the earlier HEIC-only figures.

## P14.0 RGB8 profiling

Use the P13 acceptance commands through the step that records the candidate
commit. On each host, keep the working tree clean and use a Git checkout
containing the P13 revision `7cdefee1071654bf7db9c9ca3e81dc5323ccdd28`.
A second checkout at that revision can be supplied as the first argument
of `profile-avif.sh` when the candidate checkout is shallow.

```sh
bash benchmarks/heic-public/profile-avif.sh
python3 benchmarks/heic-public/profile_avif.py "$data" --append "$data/measurements.json"
```

The old tree is extracted below the work directory. Only the timing entry
point, its export and the diagnostic CLI are backported. The two profiling
builds have their own target directories and the production workers remain
untouched. The diagnostic rechecks the dav1d library and each RGB digest,
then alternates both versions on the first CPU. Two warmups precede twelve
recorded processes for each file and version.

On a machine with the two completed reports, run

```sh
python3 benchmarks/heic-public/p14_report.py \
  "$ARM64_REPORT" "$X86_64_REPORT" --output target/p140-results
python3 -m unittest discover -s benchmarks/heic-public
```

The [published tables](../../docs/p140.zh-CN.md) distinguish process peak RSS
and elapsed time from the serial breakdown. The latter times native calls,
pixel work (including validation, conversion, grid copies and output stores)
and the remaining wall time. CPU time is reported separately. Each component
uses its own median. The upstream median divided by the measured dav1d median
estimates how far removing all other work could go at unchanged codec cost.
It does not predict parallel speed or guarantee a fixed cost for future versions.

`sensitivity.csv` recomputes speed and RSS twelve times per comparison,
omitting one matched round at a time. The range checks whether a single
round could change a near-threshold result within this batch. It is not
a confidence interval. All official scores retain all twelve trials.

The [P14 acceptance report](../../docs/p14.zh-CN.md) adds two-CPU profiles.
The current worker runs a separate verification and two warmups, then
records twelve trials per image. In `parallel.csv`, `caller_ns` counts the
calling thread and `helpers_ns` counts all other threads in the process.
`cpu_over_wall` is the median of per-trial CPU time divided by wall time.
Decoder and pixel intervals can overlap between threads. Adding them can
exceed elapsed time. Only the production measurements determine the scores.

To check the [first](../../docs/p14/initial/decode-summary.csv) and
[final](../../docs/p14/decode-summary.csv) P14 scores and the
[P15 rerun](../../docs/p15/decode-summary.csv) offline, run
`python3 -m unittest discover -s benchmarks/heic-public -p test_p14_archives.py`.
The test checks cross-run RGB digests, recomputes scores from 1,680 readings
per snapshot and independently verifies the worker CPU accounting.

### P17 sequence latency and paired grid controls

Use the same Linux host and separate clean checkouts at the P17 benchmark
commit and P16 (`cca9a34`). Run the RGB8 setup first. Keep `WORK` set to the
absolute public fixture directory containing `heic-rs/tests/fixtures/flat-64.heic`.
The following command builds both probes with the same Rust compiler,
checks the resolved native libde265 1.1.3, generates three sequences locally
and runs 36 fresh processes per case and revision after two warmups.

```sh
bash benchmarks/heic-public/p175_latency.sh ../prior
```

After collecting both architectures and running `p14_report.py`, combine the
two exported latency files with the corresponding RGB8 build records.

```sh
python3 benchmarks/heic-public/p175_report.py results/{ARM64,X64}/latency.csv --output docs/p17
python3 -m unittest discover -s benchmarks/heic-public -p test_p14_archives.py
```

The [paired groups](../../docs/p17/native-paths.csv) use only the same eight
HEIC grids for one-to-two CPU scaling. The two untiled files have a separate
single-CPU entry. The [sequence results](../../docs/p17/latency.csv) include
index creation and either decoding the first frame or making 4,096 timestamp
and sync-point queries. All samples in this synthetic input are sync samples.
Peak RSS includes the input. The probe timer excludes file I/O and process
startup. A pinned logical CPU does not by itself imply OS-level isolation.

### P18 sample description changes and HEIC Grid diagnostics

Run the existing RGB8 suite on each Linux host first, including the six standard
HEIC inputs. Use the P18 worker checkout at `a7ed536` and a clean P17 checkout
at `41972823842ab1368ab9c5a68b15a0486103f1b1`. Keep the input directory in
`WORK` and the preceding score file at `$WORK/measurements.json`. The latter
must record the full P18 commit, CPU IDs and verified RGB digests. Use a fresh
work directory per run. The script builds two normal probes from the same Rust
file and a third diagnostic executable with the optional benchmark feature.

```sh
bash benchmarks/heic-public/p175_latency.sh ../prior --p18
```

The added movie contains 106,560 independent 64×64 HEVC samples. The description
index changes every 48 frames between two identical hvcC records. This isolates
table handling while holding the decoder configuration fixed. It does not time
midstream codec reinitialization. Reading packets includes index construction,
traversal and a rolling digest over each description index and all payload bytes.
Each task alternates process order and discards two warmups before 36 measured
pairs. The nearest-rank P95 uses observation 35.

Use the current reporting scripts after copying the three per-host files into
`results/ARM64` and `results/X64`. The Grid diagnostic measures four inputs,
two CPU budgets and twelve repetitions after two warmups. Its CPU affinity and
pixel hashes must match the scored runs. Worker times may overlap. Direct RGB
stores count toward conversion, separate canvas transfers include band lock
waits. These diagnostic spans are excluded from speed and RSS scoring.

```sh
python3 benchmarks/heic-public/p14_report.py results/{ARM64,X64}/measurements.json --output docs/p18
python3 benchmarks/heic-public/p175_report.py results/{ARM64,X64}/latency.csv --output docs/p18 --p18
python3 benchmarks/heic-public/p185_report.py results/{ARM64,X64}/grid.csv --output docs/p18
python3 -m unittest discover -s benchmarks/heic-public -p test_p14_archives.py
```
