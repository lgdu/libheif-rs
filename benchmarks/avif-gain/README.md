# AVIF gain map benchmark

## P20 library time and whole-process memory

On a clean Linux machine with Rust 1.85, a C/C++ toolchain, CMake,
Python 3.11+, NumPy, curl and dpkg-deb, run

```sh
bash benchmarks/avif-gain/p20_hdr.sh "$(mktemp -d)"
```

The [manual comparison](../../.github/workflows/p20-hdr.yml) uses the same
17 inputs as the [HDR study](../../docs/avif-hdr.zh-CN.md) with one and
four CPUs on x86-64, one and two on ARM64. The fixed Debian dav1d 1.5.1
library is identical on both paths on each host. Each comparison verifies
the decoded layers and the complete display output before measuring them.
The two measurements use different programs.

* **Library time** covers opening an in-memory file, decoding the base
  with any alpha and reading the separate gain image at its own depth.
  Both programs receive the same untimed metadata. Rust resolves the gain
  through its public API. The reference can use the ID directly. Neither
  program runs the external C++ tone mapper. The diagnostic link retains
  the original object files and times calls at the dav1d API boundary.
  For serial calls subtract the union of codec intervals from wall time.
  For parallel grids subtract caller and native child CPU from process CPU.
  Callbacks count towards the library. Save both clocks.
* **Full decode** uses the ordinary display workers without any meter.
  This includes composition to linear BT.2020 RGB16 or RGBA16 at one stop
  of headroom. The reference uses libheif plus its separate C++ compositor.
  Record median elapsed time and maximum process RSS including inputs,
  temporary memory, decoder, libraries and final pixels.

Each program runs twice for warmup and 12 times in alternating order.
Only library time (at least 2×) and full-process RSS (at least 30% lower)
determine acceptance. Full elapsed time is reported for every case.
For the three locally generated Q90 grids, the historical encoder and
decoder CPU budgets match. The one-CPU bitstream can differ from the
parallel one. A separate `grid_cross` section decodes both bitstreams
again with the opposite budget and verifies their input and pixel hashes.
Keep these controls separate from the 17-case panel.
The older study below retained its original end-to-end timing criterion.

## Original interoperability and quality study

`run.py` checks ISO 21496-1 interoperability, file size and quality at Q80 and Q90. Performance scores cover **Q90 decoding and HDR composition only**.

- **A** uses libheif 1.23.7 for AVIF grids, item access and image coding. The C++ reference writes and reads `tmap` through generic item APIs and implements HDR composition independently.
- **D** uses Rust `heif-avif`. Both stacks use the same libaom 3.12.1 for encoding and dav1d 1.5.1 for decoding. Both architectures use libheif with HEVC disabled. Its decoder process also loads libaom. The Rust decoder links only dav1d. `host.json` records the actual library and worker hashes.

## Build and run

Use Linux, Rust 1.85+, C11, C++17, CMake, pkg-config, Python 3.11+ and NumPy. Expose the two codec development packages through pkg-config. From the repository root, set `LIBHEIF_SRC` to an unpacked libheif 1.23.7 release and use a fresh build directory.

```bash
export GAIN_WORK="$PWD/target/avif-iso"
export UPSTREAM="$GAIN_WORK/upstream"
ref="$UPSTREAM/checkout/target/libheif-bench"
cmake -S "$LIBHEIF_SRC" -B "$ref/build" -DCMAKE_BUILD_TYPE=Release \
  -DCMAKE_INSTALL_PREFIX="$ref/install" -DCMAKE_INSTALL_LIBDIR=lib -DBUILD_SHARED_LIBS=ON \
  -DWITH_DAV1D=ON -DWITH_DAV1D_PLUGIN=OFF -DWITH_AOM_DECODER=OFF \
  -DWITH_AOM_ENCODER=ON -DWITH_AOM_ENCODER_PLUGIN=OFF -DENABLE_PLUGIN_LOADING=OFF \
  -DWITH_LIBDE265=OFF -DWITH_X265=OFF -DWITH_X264=OFF -DWITH_OpenH264_DECODER=OFF \
  -DWITH_LIBSHARPYUV=OFF -DWITH_EXAMPLES=OFF -DWITH_GDK_PIXBUF=OFF \
  -DBUILD_TESTING=OFF -DBUILD_DOCUMENTATION=OFF \
  -DENABLE_MULTITHREADING_SUPPORT=ON -DENABLE_PARALLEL_TILE_DECODING=ON
cmake --build "$ref/build" --parallel 2
cmake --install "$ref/build"
export LD_LIBRARY_PATH="$ref/install/lib:$(pkg-config --variable=libdir dav1d):$(pkg-config --variable=libdir aom)"
export OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1 MKL_NUM_THREADS=1
bash benchmarks/avif-gain/build.sh
python3 benchmarks/avif-gain/run.py --work "$GAIN_WORK" --output "$GAIN_WORK/results"
```

Choose a new output directory for each run. Use `--verify-only` to skip timing. Run `python3 benchmarks/avif-gain/test_run.py` for lightweight checks without codecs.

## Inputs

The default case **S** is synthetic. To include both phone crops, use `--raw DIR` with three headerless files named `S`, `P` and `T`. Each contains tightly packed sRGB RGB8 followed by the gain samples at half width and height. Optionally pass `--checksums FILE` with a JSON object mapping case letters to SHA-256 digests of these buffers.

| Case | Base | Gain | Source |
| --- | --- | --- | --- |
| S | 512×384 | RGB8 | Synthetic ramps and texture |
| P | 1536×1152 | Y8 | P17, 3024×4032 Display P3 |
| T | 1920×1056 | RGB8 | T01, 3840×2160 sRGB |

Alternatively, add `--phone P17.heic --three T01.heic --heic-decode PATH`. Build that input worker with `cargo build --locked --release --manifest-path benchmarks/heic-iso/src/Cargo.toml --bin rust --target-dir "$GAIN_WORK/cargo"` and use `$GAIN_WORK/cargo/release/rust` as the path. For this step, make libde265 1.1.3 available to pkg-config and the dynamic loader. It center-crops both planes and converts P's base to sRGB with clipping. Grid tests reuse the gain samples with a common 0–2 stop curve, unit gamma and 1/64 offsets. Quality is relative to these prepared inputs.

## Reading results

Both decoders must agree byte for byte on metadata, base RGB, gain and linear BT.2020 RGB16 at one stop of display headroom for each writer's file. NumPy independently reconstructs the grid output within one RGB16 code value. `quality.csv` records size, MAE, PSNR and differences between writers. The reference hides `tmap`. Rust hides the gain and puts `tmap` first in the `altr` group. `direct.csv` covers untimed single-image checks including synthetic 10-bit PQ and HLG reverse maps.

Each timed pair reads the same Rust-written 2×2 grid. Workers inherit CPU affinity `4` or `0,1,3,4` on x86-64 and `1` or `0,1` on ARM64. After two warmups per engine, 12 rounds alternate the execution order in fresh processes. Set `--rounds` to a positive even count to change this.

`trials.csv` records wall time from compressed bytes in memory to completed HDR pixels, excluding file I/O, encoding and verification. Peak RSS comes from `wait4` and includes input, output, codecs and resident libraries. `summary.csv` uses each engine's median time and maximum RSS. A case passes when A takes at least twice as long as D and D uses at most 70% of A’s peak RSS.

## Public AVIF files

Build the workers above first. From the repository root, use the same environment to run either or both suites. Images stay in the local build directory. Both manifests pin SHA-256 checksums. Omit `--download` to work entirely from a prepopulated cache.

```bash
python3 benchmarks/avif-gain/public.py --work "$GAIN_WORK" \
  --download --data "$GAIN_WORK/public" --output "$GAIN_WORK/public-results"
bash benchmarks/avif-gain/build-official.sh
python3 benchmarks/avif-gain/official.py --work "$GAIN_WORK" \
  --download --data "$GAIN_WORK/official" --output "$GAIN_WORK/official.csv"
python3 -m unittest discover -s benchmarks/avif-gain -v
```

- [public.json](public.json) has 18 original files with ISO gain maps. The worker verifies metadata, RGB, gain samples and HDR output against the reference. Ten cases also run with parallel workers and enter the timing table. Use `--all-times` to include all ten Eric Chan photos in both modes, `--case L1` to select a single input or `--verify-only` to skip timing. This cache uses the basename of each URL.
- [official.json](official.json) includes all 251 AVIF paths in two pinned AOMediaCodec trees. This cache preserves repository names and relative paths. The single-thread sweep compares the primary image at native bit depth with alpha where present. Files containing the four bytes `tmap` also go through explicit gain extraction and HDR composition. The marker is a candidate filter. Each reader parses the actual item graph. Negative tests, animation and repeated content are included. A rejection can reflect a benchmark restriction. Neither a common rejection nor a successful primary decode establishes HDR conformance.
- [The per-file results](../../docs/avif-official.csv) record the native width, height, depth and channel count for primary images, width and height for gain maps and byte count for HDR outputs. Only matching layouts and byte digests count as `same`. Five libavif files also occur in the timed set. See the [results and scope](../../docs/avif-gain.zh-CN.md).

## AV1 picture selection

Run the following after fetching the official corpus and building both workers.
The first command checks 251 primaries and 30 additional HDR results. For a
Rust-only primary, it also checks native YUV against the independent digest at
one and four threads. The second rebuilds pinned libavif and verifies the
[selection table](../../docs/avif-selection.csv) directly. Use the same CMake,
dav1d and optional `--archive PATH` as the libavif check below.

```bash
python3 benchmarks/avif-gain/official.py --work "$GAIN_WORK" \
  --data "$GAIN_WORK/official" --output "$GAIN_WORK/official.csv" --check
python3 benchmarks/avif-gain/selection.py --work "$GAIN_WORK" \
  --data "$GAIN_WORK/official" --output "$GAIN_WORK/selection.csv" --check
```

Quebec selects operating point 2. Apple item 1 needs an explicit request for
point 1 to obtain its complete base layer. Item 2 contains both layers. For
the Android Chimera file, libavif reads the full 95-frame track and emits
only the first frame for comparison with the independent AV1 item. A mixed
monochrome and color grid must fail while a valid shared-tile control must
decode identically. Explicit selections never count as primary successes.

## AVIF sequence replay

After the official corpus download, rebuild the workers and run the track
check with the same reference installation. Pass `--archive PATH` to reuse
the pinned libavif source archive offline.

```bash
bash benchmarks/avif-gain/build-official.sh
python3 benchmarks/avif-gain/sequence.py --work "$GAIN_WORK" \
  --data "$GAIN_WORK/official" --output "$GAIN_WORK/tracks" --check
```

The [track inventory](../../docs/avif-tracks.csv) covers all eleven `avis`
paths. The [frame report](../../docs/avif-sequence.csv) uses one row per
path and frame in the first pass, including both copies of Chimera and
alpha_video. Ten inputs produce 313 frames in full. The negative control
produces a matching first frame, then all three readers fail on a hidden-only
alpha sample. The Rust iterator must stop after this error.

Compare the original color sample bytes, lengths and durations with libheif
even for the split-tile stream. Check integer PTS and durations, every visible
YUV row and the end of the stream at one and four Rust threads. libavif
reports PTS directly. Accumulate libheif durations in media ticks. Compare
native alpha and depth with libheif, and full-range alpha with libavif.
The latter exposes only the color picture for the depth file.
The Android Chimera file lacks `pitm`. Verify the libheif open failure,
compare its pictures directly with libavif and require the full sample
stream to match the Netflix file used for the three-way comparison.

Replay each of the three complete infinite loops twice with libheif and
Rust and compare each pass to libavif's single pass. Generate two 64×64
variable-rate AV1 sequences with libheif using 100, 250 and 400 ticks per
frame. The second has a finite three-play edit. Request up to four plays
and verify the natural stop after nine frames. These synthetic clips,
extra passes and the independent primary-image replay are excluded from
the 314 output rows.

The same command generates the [seek report](../../docs/avif-seek.csv).
It includes every first-pass sample (315) plus the second pass of the
three complete looping sequences (15). For each target in reverse order,
compare frame-number and timestamp seeks at one and four threads with
frame delay 1, then at four threads with frame delay 4. Include
both the first and last valid tick when distinct. Verify the target bytes
against sequential decoding and the next read against the successor, even
across loop boundaries. Repeat the timing checks on both synthetic clips.

A fresh libavif decoder calls `avifDecoderNthImageTiming` and
`avifDecoderNthImage` for each physical sample. Repeat rows reuse these
results. Check color and full-range alpha against sequential playback.
The depth plane is checked against Rust sequential playback and libheif.
The last frame of the 12-bit clip has color sync index 3 and alpha sync
index 4. Both tracks restart at 3. On the split-tile input libavif reports
a color error at index 1 when seeking directly. Rust restarts at 0 and
matches the sequential pixels. All paths reject the missing alpha output.
The `restart` column is blank only for this failed target.

The [delayed replay](../../docs/avif-delay.csv) checks the same samples with
four threads and a frame delay of four. `max_pending` counts submitted color
samples still waiting for output. Require zero pending samples at every
successful end of a pass. The 329 display frames include the extra loops.

The [edit checks](../../docs/avif-edits.csv) use temporary copies of six
official animations and the generated variable-rate clip. A replacement
`moov` preserves all original media offsets. `edits` uses movie duration
followed by `@` and signed media start. An independent interval intersection
maps the unmodified reference planes into display order. Check sequential
playback, both seek methods and continuation with one low-latency worker
and four frame-parallel workers. Check one physical pass with edit processing
disabled. For all nine cases libheif 1.23.7 plays the physical samples under
both policies. libavif 1.4.2 plays the physical samples for six cases and
rejects all three repeating multi-entry lists. None of these temporary
files count toward the original 251 paths.

## Independent libavif readback

Use CMake 3.22+, tar and the same dav1d development files to build the official libavif reader from the revision in `official.json`. The check downloads and verifies the source archive, including the upstream test vectors. Pass `--archive PATH` to reuse a verified local copy.

```bash
python3 benchmarks/avif-gain/check-libavif.py --work "$GAIN_WORK" \
  --output "$GAIN_WORK/libavif.csv"
```

The test asks libavif to discover gain maps, checks the synthetic metadata and requests linear BT.2020 RGB16 at one stop. It records successful rendering, fallback to the base, rejected metadata and the unsupported ICC rendering path. Pixel equality is checked separately against the libheif and C++ reference. For public measurements, `public.py --diagnose` reports differing channel counts and maximum code errors in `differences.csv`. It skips timing on mismatches and exits unsuccessfully after the sweep.

## Straight-alpha PQ fixtures

After building both sets of workers, replay the pinned reports with a separate
output path. The first command checks every path, operation, result class and
layout against [the previous sweep](../../docs/avif-official.csv). It verifies
pixel equality between the two current readers on each successful input.
The second command also uses the pinned libavif source. As above, pass
`--archive PATH` to use a cached source archive.

```bash
python3 benchmarks/avif-gain/official.py --work "$GAIN_WORK" --check \
  --data "$GAIN_WORK/official" --output "$GAIN_WORK/replay.csv" \
  --wide-alpha-output "$GAIN_WORK/avif-alpha-precision.csv"
python3 benchmarks/avif-gain/alpha-libavif.py --work "$GAIN_WORK" \
  --data "$GAIN_WORK/official" --output "$GAIN_WORK/alpha-libavif.csv"
```

The sweep runs the default and `AlphaPrecision::Libheif` decoders on each
RGBA primary. The three extra columns record coded alpha depth, compatibility
layout and its comparison with libheif. All 29 readable RGBA primaries have
matching color and alpha depths. The optional `--wide-alpha-output` also
compares both RGBA10 policies on the 19 RGBA8 inputs. It checks all RGB words
against libheif and independently checks the rounded and bit-replicated alpha
words. With `--check` it also compares the counts with the
[pinned RGBA10 results](../../docs/avif-alpha-precision.csv).
Run [the synthetic suite](../alpha/check.sh) for mixed depths and both byte orders.

The four fixtures are part of the 251 paths. For these inputs
`decode-rust` emits straight RGB for the `rgb` and `display-hdr` operations
and preserves coverage in `display-rgba`. The original worker uses libheif to
decode both inputs and a separate C++ implementation to composite RGB.
The alpha check requires identical outputs at both thread budgets, exact
10-bit to 16-bit coverage conversion and agreement with an independent
NumPy calculation within one RGB16 code. It includes colours under fully
transparent pixels.

[The diagnostic columns](../../docs/avif-alpha.csv) compare native libavif
and Rust separately. `raw16` retains each API's own scale. `sdr_white16`
aligns clipping and SDR white. `libavif_replay16` applies the independent
formula to the scaled libavif inputs. `formula16` uses the Rust RGB inputs.
See [the sample analysis](../../docs/avif-alpha.zh-CN.md) for the different
orders of gain resampling and colour conversion.

## Native libavif profile and transparent benchmarks

The `libavif-rgba` worker calls `decode_iso_hdr_rgba_libavif`. It reproduces
libavif's YUV-first scaling and integer clipping at SDR white. The reader in
`alpha-libavif.py` builds the pinned source with its bundled scaler and
`-ffp-contract=off`. It requires zero coverage error and at most one RGB16
code of absolute error in `compat_alpha16` and `compat16`, respectively.
Compare within an architecture because the scaler uses different horizontal
interpolation precision on x86 and ARM. Use `--threads 1 --threads 2` for the
two-core ARM64 run. The default is one and four threads.

The timed path uses the **default** one-stop extended BT.2020 renderer.
The original worker asks libheif for RGBA10 in one decode and writes straight
RGBA16 in the independent compositing loop. The Rust worker returns the same
packed format through `decode_iso_hdr_rgba_with_options`. Both include
alpha decoding and packing. All channels must match byte for byte before
measuring. A1 through A4 follow the order in [the fixture table](../../docs/avif-alpha.zh-CN.md).
Add `--download` to fetch only the four files and verify their digests.

```bash
python3 benchmarks/avif-gain/transparent.py --work "$GAIN_WORK" \
  --data "$GAIN_WORK/official" --output "$GAIN_WORK/transparent"
cargo build --locked --release --manifest-path benchmarks/avif-gain/Cargo.toml \
  --features stage --bin stage-rust --target-dir "$GAIN_WORK/cargo"
python3 benchmarks/avif-gain/stages.py --work "$GAIN_WORK" --rounds 5 \
  --data "$GAIN_WORK/public" --official "$GAIN_WORK/official" \
  --output "$GAIN_WORK/stages"
```

The last command needs the ten timed files from `public.py`. It profiles
one CPU separately and checks the output against the ordinary worker.
It records dav1d calls, frame validation and pixel conversion, HDR composition
including output writes, and remaining work. Each summary row is the median
wall-time trial with all of its component spans. CPU time is a separate
process-wide diagnostic. The acceptance worker is built without `stage`.

## Associated alpha and mixed depths

After `build.sh`, run the synthetic oracle on the same Linux x86-64 setup.

```bash
python3 benchmarks/avif-gain/alpha-hdr.py --work "$GAIN_WORK" --output "$GAIN_WORK/alpha-hdr.csv"
```

It uses 18 files with two-tile coverage at 8, 10 and 12 bits, with an SDR,
PQ or HLG base. Check both association flags, straight and associated
linear output and one and four workers. libheif reads RGB and separately
decodes the native alpha plane with NCLX passthrough. The C++ reference
unassociates before transfer and gain. Python checks the alpha ramp and
the output multiplication. No timings are collected. To test the HEIC
and AVIF color and alpha planes, use the full libheif build from
`benchmarks/libheif/build.sh` and run
`python3 benchmarks/alpha/run.py --output target/alpha-depth.csv`.

The optional `alpha-libavif.py` check uses native RGBA16 output for all
four straight PQ fixtures. A separate in-memory check covers 1024×1024
premultiplied luma and coverage pairs and two base offsets. This distinguishes
the native float rounding from the default integer coverage conversion.

## P20 layer time and full HDR memory

Use the [native workflow](../../.github/workflows/p20-hdr.yml) on Linux
x86-64 with AVX2 and four logical CPUs or ARM64 with NEON and two CPUs.
Use Rust 1.85.0, Python 3.11 or newer, NumPy, CMake and a native C++ compiler.
The two readers share the installed dav1d 1.5.1 binary from a pinned package.
The [report](../../docs/p204-hdr.zh-CN.md) describes how the independent
diagnostic programs subtract decoder time when multiple tiles overlap.
The reference uses libheif for layer decoding and a separate display mapper
for full HDR. Only the latter comparison measures end-to-end time and RSS.

```sh
work=$(mktemp -d)
RUSTUP_TOOLCHAIN=1.85.0 bash benchmarks/avif-gain/p20_hdr.sh "$work"
```

Collect one JSON from each machine, in hosted x86-64, hosted ARM64 and
self-hosted ARM64 order. Check file, layer and final pixel digests for the
14 public inputs and both encodings of each of the three generated grids.
The six extra rows per machine let you compare one and multiple decoder CPUs
on each identical compressed grid. They remain separate from the 34 primary
rows per machine.

```sh
python3 benchmarks/avif-gain/p20_hdr_report.py x86.json arm.json private.json --output target/hdr-report
python3 -m unittest discover -s benchmarks/avif-gain -p test_p20_hdr.py
python3 benchmarks/heic-public/view_p20.py --output target/p20.html
```

The final two commands independently replay the committed records and
render an offline report without fetching any samples.

## View the published results offline

For the earlier end-to-end comparison, run the command below.

```bash
python3 benchmarks/avif-gain/view_hdr.py --output target/avif-hdr.html
```

This loads the two committed summaries from `docs` and checks the dimensions,
verdicts and timing spans. The generated file is self-contained. Filter by
platform, thread budget or sample group to inspect all 68 measurements and
28 single-thread diagnostics. The comparison with half of the reference
time is a diagnostic estimate and does not affect the verdicts.
