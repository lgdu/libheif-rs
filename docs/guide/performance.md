# Performance measurements

[Guide](README.md) · [Project home](../../README.md)

[HEIC](#heic-decode-performance) · [AVIF](#avif-decode-performance-at-p204) · [AVIF HDR](#avif-hdr) · [Linux SDK](#linux-shared-library) · [Earlier HEIC results](#earlier-heic-comparison-at-5e09f76) · [Run the benchmark](#benchmark-upstream-libheif-on-linux)

To explore the measured pairs offline, run
`python3 benchmarks/heic-public/view_p20.py --output target/p20.html`.
The three main panels measure the Rust API. The dashboard also shows the
shared library, HEIC with the original decoder and fixed-bitstream AVIF HDR
as separate comparisons.
Select an HEIC point to compare the original and Rust libraries using
libde265, then see how the same Rust program performed with libde265-rs.

## AVIF decode performance at P20.4

The two implementations used the **same dav1d 1.0.0 binary** on each machine.
Across [24 comparisons](../p20/perf/decode.csv), time spent in libheif improved
by **3.33–9.86×** and peak process RSS fell by **31.7%–57.9%**.
Full RGB8 decode was **1.15–1.99×** as fast. All outputs matched.

Four public opaque images ran on one and two logical CPUs on hosted x86-64,
hosted ARM64 and self-hosted ARM64 Linux. The [report](../p204-perf.zh-CN.md)
includes the [12 trials per configuration](../p20/perf/trials.csv).
Separate [instrumented runs](../p20/perf/self-trials.csv) subtract time inside
dav1d. For parallel grids we use accumulated CPU time outside the codec so
one tile's decode cannot hide another tile's colour conversion.

### AVIF HDR

All [102 layer comparisons](../p20/perf/hdr-decode.csv) passed both targets.
With the same dav1d 1.5.1 library in each pair, the work outside the codec was
**2.20–6.66× faster** and peak RSS was **32.15–52.18% lower**. Full decode and
composition ran at **1.01–3.01×** the reference speed. The reference combines
libheif 1.23.7 with an external display mapper. The independent library timer
stops after the base, alpha when present, and gain layers are available.
The [report](../p204-hdr.zh-CN.md) covers 14 public inputs and three generated
grids. The [18 extra comparisons](../p20/perf/hdr-grid-cross.csv) exchange the
CPU budgets to compare identical grid bitstreams.
All 102 full decodes in the primary comparison were at least as fast as
the reference in this run. In the fixed-bitstream cross-check, the `S`
grid on hosted ARM64 with two CPUs took 6.108 ms instead of 5.857 ms,
an increase of 4.3%. All 18 extra comparisons passed the library time and
RSS targets.

## HEIC decode performance

### P20.4 results at [5fe32a5](https://github.com/lgdu/libheif-rs/tree/5fe32a5a3c1ce99c7820a1bd1de6a4e667129949)

We compared libheif 1.23.7 and libde265 1.1.3 with the same Rust executable
loading either the official libde265-rs v0.1.2 shared library or libde265 1.1.3.
Ten images ran on hosted x86-64, hosted ARM64 and self-hosted ARM64 Linux.
The eight grids ran on one and two logical CPUs. Two untiled images ran on
one CPU. All 54 full RGB8 outputs matched, including the two phone photos.

| Rust HEIC decoder | Time outside the decoder | Peak RSS reduction | Full decode speedup | Both targets |
|---|---:|---:|---:|---:|
| libde265-rs v0.1.2 | 2.88–6.80× faster | 30.79–39.45% | 2.21–4.51× | 54/54 |
| libde265 1.1.3 | 3.01–6.36× faster | 15.21–33.65% | 1.10–2.34× | 35/54 |

The targets are 2× faster work outside the decoder and 30% lower peak
process RSS. Full decode speed is reported separately. The Linux SDK
uses libde265-rs. The [project home page](../../README.md#heic-decode-performance)
shows the two-CPU `phone-48mp` rows for hosted x86-64 and self-hosted ARM64.
The [per-image report](../p20/perf/heic-decode.csv) lists all three machines.

We used two warmups and 12 fresh processes per configuration. The
[uninstrumented runs](../p20/perf/heic-trials.csv) measure median elapsed time
from resident input to complete RGB8 and maximum RSS including the input,
decoder and output. [Separate runs](../p20/perf/heic-self-trials.csv) subtract
the union of decoder calls from elapsed time on one CPU. On two CPUs we
subtract decoder API and worker CPU time from process CPU time to retain
overlapping conversion work. The [measurement notes](../p204-heic.zh-CN.md)
detail the 19 RSS misses with the original decoder. Both configurations passed
all 12 phone comparisons.

## Linux shared library

We measured a [C11 program](https://github.com/lgdu/libheif-rs/actions/runs/52640324991) and a [C++ program](https://github.com/lgdu/libheif-rs/actions/runs/52640324991)
using the same C ABI. Within each panel one executable loaded either the original
libheif 1.23.7 or the Rust library in a fresh process. Both panels used identical
library binaries on each Linux architecture. The SDK used libde265-rs v0.1.2
for HEIC. The [original codec control](https://github.com/lgdu/libheif-rs/actions/runs/52640328577) kept libde265 1.1.3 on both
sides. Each AVIF pair used the same dav1d. All visible RGB8 bytes matched.

| Inputs | Outside codec | Peak RSS reduction | Full speed ratio | ≥2× outside codec | ≥30% less RSS | Both |
|---|---:|---:|---:|---:|---:|---:|
| [C11 · 14 RGB8 images](../p20/perf/sdk-c11-images-decode.csv) | 2.31–9.68× | 33.10%–56.05% | 1.16–4.49× | 52/52 | 52/52 | 52/52 |
| [C++ · 14 RGB8 images](../p20/perf/sdk-images-decode.csv) | 2.41–9.78× | 23.33%–51.56% | 1.17–4.53× | 52/52 | 37/52 | 37/52 |
| [C11 · 8 small images](../p20/perf/sdk-c11-decode.csv) | 3.16–8.29× | 30.59%–49.33% | 1.21–3.54× | 32/32 | 32/32 | 32/32 |
| [C++ · 8 small images](../p20/perf/sdk-decode.csv) | 3.03–7.93× | 12.58%–38.71% | 1.22–3.54× | 32/32 | 11/32 | 11/32 |
| [C++ · original codecs · 8 small images](../p20/perf/c-decode.csv) | 2.33–4.76× | -12.55%–27.12% | 1.00–1.69× | 32/32 | 0/32 | 0/32 |

The first two rows cover the same ten HEIC and four AVIF inputs as the Rust
RGB8 benchmarks on the same CPU budgets. The smaller sets overlap with these
images. Read each row separately. Negative reductions indicate higher RSS.

The [C11 client](../../benchmarks/heic-public/reference_rgb.c) loads libstdc++
only when using the original library. The [C++ client](../../benchmarks/heic-public/reference.cc)
uses that runtime with both providers. For a 64 × 64 image, the RGB8 output
takes just 12 KiB. Application and library pages can account for much of the
peak. We keep them in the score and compare each client with its own baseline.

For eligible rotated or cropped 8-bit HEIC files, the reader stages I420 strips
inside the RGB allocation. It expands the strips in reverse after releasing the
decoder. The [per-input comparison](../p20.zh-CN.md#小图的固定内存开销) tracks the
four dual-CPU results on two images that missed the previous C11 memory target.

The [static SDK checks](https://github.com/lgdu/libheif-rs/actions/runs/52640324991) matched 357 public inputs, 87 high-depth
outputs and 119 animation frames between both Rust library forms. See the
[SDK binary digests](../p20/distribution/linkage.csv) and [symbol counts](../p20/distribution/abi.csv).
We measured the shared library for the performance tables.

The [measurements](../p20.zh-CN.md#同一个-c-客户端替换动态库) use
12 fresh processes per configuration, median elapsed time and maximum RSS.
We time work outside the codec in separate runs. Only this time and
full-process RSS determine a pass. The [replay tool](../../benchmarks/c-api/p20_dynamic_report.py)
checks the raw trials and can match the downloaded SDK archives to the
binaries used for measurement. The [offline viewer](../../benchmarks/heic-public/README.md#inspect-the-p20-comparisons)
shows the gap to each target and compares resident mappings at six checkpoints
in separate diagnostic processes.

```sh
python3 benchmarks/c-api/p20_dynamic_report.py docs/p20/perf --snapshot
# With the matching Ubuntu archives downloaded into the same directory
python3 benchmarks/c-api/p20_dynamic_report.py docs/p20/perf --snapshot --packages "$packages"
```

## P18 results at [a7ed536](https://github.com/lgdu/libheif-rs/tree/a7ed5365054ffe8af2c448f411e3424ba3d4e781)

We measured the time to decode HEIC and AVIF files from memory to complete RGB8 primary images on two self-hosted
Linux machines. The HEIC baseline is **[libheif 1.23.7](https://github.com/strukturag/libheif/releases/tag/v1.23.7) + [libde265 1.1.3](https://github.com/strukturag/libde265/releases/tag/v1.1.3)**.

With [libde265-rs v0.1.2](https://github.com/lgdu/libde265-rs/releases/tag/v0.1.2),
**36/36 HEIC comparisons** reached both 2× speed and 30% lower process peak RSS.
The 24 MP and 48 MP phone photos met both targets in 8/8 comparisons.
The [P18 per-file results](../p18/decode.csv) use the original end-to-end time target.
Times and peak RSS are rounded to whole milliseconds and MiB. Speedups use the
unrounded times.
On two x86-64 CPUs the 1024² checkerboard used 8,984 KiB compared with
12,984 KiB upstream, a 30.81% reduction and a 3.79× speedup.

The HEIC gains include the decoder change. Keeping libde265 1.1.3 on both
sides reached both targets in **0/36** cases. With dav1d 1.0.0 on both
sides, AVIF met the speed target in **1/16** cases and the memory target
in **16/16**. On one CPU, dav1d accounted for 79.3–93.5% of Rust wall time.

Each cell shows **speedup · peak RSS reduction** using geometric means of
per-file ratios. We scored each file, host and CPU budget separately.
Eight HEIC grids and four AVIF files ran on one and two CPUs. Two untiled
HEIC files ran on one CPU only.

| Format | Host | One CPU | Two CPUs | Both targets |
|---|---|---:|---:|---:|
| HEIC | ARM64 | 3.205× · 35.66% | 3.535× · 35.04% | 18/18 |
| HEIC | x86-64 | 2.867× · 33.20% | 3.534× · 32.78% | 18/18 |
| HEIC, same decoder | ARM64 | 1.255× · 28.74% | 1.389× · 29.92% | 0/18 |
| HEIC, same decoder | x86-64 | 1.441× · 27.15% | 1.694× · 29.20% | 0/18 |
| AVIF | ARM64 | 1.311× · 41.30% | 1.538× · 50.90% | 0/8 |
| AVIF | x86-64 | 1.479× · 37.40% | 1.704× · 47.00% | 1/8 |

Time covers parsing, decoding and producing the full RGB8 image from memory.
Peak RSS includes input, decoder, temporary storage and output. We used the
median time and highest RSS of twelve independent processes after two warmups.
The P18 comparison used separate builds for the two HEIC decoders. The
v0.1.0 Linux SDK defaults to the libde265-rs version measured here.
It requires Ubuntu 24.04 codec ABIs, including `libx265.so.199`. Check
`NEEDED` before loading the library. The packages use libaom 3.8.2 headers, so
[`auto-tiles`](../p161.zh-CN.md#最终开发包与-av1-瓦片) has no effect on the AV1 bitstream.

[Per-file results](../p18/decode.csv) · [Raw trials](../p18/trials.csv)
· [AVIF stages](../p18/stages.csv) · [Two-CPU profiles](../p18/parallel.csv)
· [P18 report](../p18.zh-CN.md) · [Previous results](../p17.zh-CN.md)

[Same-decoder grid scaling](../p18/native-paths.csv) · [Grid worker timings](../p18/grid-stages.csv) · [Sequence latency](../p18/latency.csv) · [SDK dependency lock and decoder selection](../p171-distribution.zh-CN.md)

### Earlier HEIC comparison at 5e09f76

<!-- heic-highlight:start -->
**Six tiled images, two CPUs** · libheif-rs + [libde265-rs v0.1.2](https://github.com/lgdu/libde265-rs/releases/tag/v0.1.2)

- **ARM64** · 3.50× as fast, 35.1% lower peak RSS
- **x86-64** · 3.43× as fast, 32.4% lower peak RSS
<!-- heic-highlight:end -->

The chart shows the two iPhone photos in that group. The middle bar keeps
libde265 to isolate the effect of switching to libheif-rs.

<picture>
  <source media="(max-width: 660px) and (prefers-color-scheme: dark)" srcset="../../benchmarks/heic-public/rgb8-mobile-dark.svg">
  <source media="(max-width: 660px)" srcset="../../benchmarks/heic-public/rgb8-mobile.svg">
  <source media="(prefers-color-scheme: dark)" srcset="../../benchmarks/heic-public/rgb8-dark.svg">
  <img src="../../benchmarks/heic-public/rgb8.svg" width="100%" alt="Median time and peak RSS for all three builds on 24 MP and 48 MP iPhone photos with two CPUs. See the linked per-file results for values.">
</picture>

Each cell shows **speedup · change in peak RSS** against the same host's baseline.
Above 1× is faster. Below 1× is slower. Negative percentages mean less memory.

<!-- heic-rgb8:start -->
| Linux host | CPUs | Inputs | libheif-rs + libde265 | libheif-rs + libde265-rs |
|---|---:|---|---:|---:|
| ARM64 | 1 | 2 single images | 1.58× · −18.4% | **2.91× · −39.1%** |
| ARM64 | 1 | 6 grids | 1.22× · −30.3% | **3.27× · −35.4%** |
| ARM64 | 2 | 6 grids | 1.44× · −29.6% | **3.50× · −35.1%** |
| x86-64 | 1 | 2 single images | 1.88× · −16.5% | **2.55× · −32.5%** |
| x86-64 | 1 | 6 grids | 1.39× · −29.2% | **2.99× · −33.5%** |
| x86-64 | 2 | 6 grids | 1.71× · −27.7% | **3.43× · −32.4%** |

With libde265-rs, we met both targets (at least 2× speedup and 30% lower peak RSS)
in **14 of 14 cases** on ARM64 and **13 of 14 cases** on x86-64. Each file counts once per CPU budget.
<!-- heic-rgb8:end -->

We tested six tiled images on one and two logical CPUs and two untiled images on one
CPU. All three builds produced identical RGB8 pixels. Each group shows geometric means
of per-file ratios, using median time and the highest whole-process RSS from 12 runs.
RSS includes the input, decoder and output. These numbers cover the SDR primary image only.

[Per-file results and reproduction steps](../../benchmarks/heic-public/README.md) · [x86-64 time breakdown](../../benchmarks/heic-public/README.md#where-did-the-earlier-x86-64-optimization-save-time) · [Measured values](../../benchmarks/heic-public/rgb8.csv) · [106-file correctness suite](../heic-public.zh-CN.md)

#### 早期 HEIC 测试

<!-- heic-zh:start -->
**6 张 HEIC 网格图双核解码** · libheif-rs + libde265-rs v0.1.2

- **ARM64** 速度为基线的 3.50 倍，峰值 RSS 下降 35.1%。
- **x86-64** 速度为基线的 3.43 倍，峰值 RSS 下降 32.4%。
<!-- heic-zh:end -->

[HEIC 解码实测](#heic-decode-performance)以 libheif 1.23.7 + libde265 1.1.3 为基线，分别比较保留原版解码器和换用 libde265-rs 的效果。计时从内存中的完整文件开始，到 RGB8 主图可用为止。峰值 RSS 包含输入、解码器与完整输出。各组汇总取逐图比值的几何平均。

在这组早期测试中，使用 libde265-rs 后，ARM64 有 14/14 项、x86-64 有 13/14 项同时达到 2× 加速及峰值 RSS 下降 30% 的目标。保留原版 libde265 时，没有一项同时达标。x86-64 的 6 张网格图在固定解码器的单核对照中，HEVC 调用外的耗时下降了 93.7%。

[x86-64 瓶颈分析与逐图耗时分解](../heic-rgb8-x86.zh-CN.md) · [双平台达标情况和复跑方法](../../benchmarks/heic-public/README.md)

## Benchmark upstream libheif on Linux

For the [HEIC performance comparison above](#heic-decode-performance), use the
[dedicated RGB8 benchmark](../../benchmarks/heic-public/README.md#reproduce-the-comparison).
It pins both HEVC decoders and measures total time and process RSS. The commands
below also cover AVIF, encoding and the separate core-only measurements.

From the repository root on Ubuntu 24.04, build the pinned release and run a quick check with a generated RGB image.

```sh
sudo apt-get install -y build-essential cmake pkg-config curl python3 \
  libx265-dev libde265-dev libaom-dev libdav1d-dev
benchmarks/libheif/build.sh
python3 benchmarks/libheif/run.py --synthetic 320x240 --warmup 0 --runs 1
```

For [public HEIC regression tests](../heic-public.zh-CN.md), build the
reference above, then run the following from the repository root. The
first run verifies each download against a pinned SHA-256. Omit
`--download` to run offline or use `--source libheif` to test only the
five inputs already included in the release. `--check` detects changes
to all 202 still-image outputs and five format and error controls.
All 101 stills match libheif at source depth and after depth conversion
with `AlphaPrecision::Libheif`.

```sh
bash benchmarks/heic-public/build.sh
python3 benchmarks/heic-public/replay.py --download --check
```

For a local directory containing both HEIC and AVIF files, run `python3 benchmarks/libheif/run.py --corpus /path/to/images`. Use `--case heic-decode` for a single operation. Use opaque still images within the format limits above. By default, each operation reports libheif self time, peak working heap and total peak heap. The [working heap comparison](../working-memory.zh-CN.md) excludes visible output pixels or the final encoded file while their storage is live. It counts padding, unused capacity and temporary copies. Native codec execution and private memory are excluded. Timing and heap accounting use separate processes. Results stay in `bench-results/`. CI uses generated images only. See the [benchmark guide](../benchmarks.zh-CN.md) for RGB inputs, measurement boundaries and the JSON fields.

For paired decode comparisons, select the decoder with `--case`. Omitting it preserves the original AVIF default. The controller verifies RGB8, visible native planes (Y8/Y10/Y12, I420/I010/I012, I422/I210/I212 or I444/I410/I412) and NCLX before measuring both implementations on the same compressed file. The reference and Rust worker must load the same codec version.

```sh
cargo build --release --locked -p heif-heic -p heif-avif --features bench --examples
python3 benchmarks/libheif/run.py --compare-rust --case heic-decode --synthetic 1920x1080
python3 benchmarks/libheif/run.py --compare-rust --case heic-decode --corpus /path/to/heic
python3 benchmarks/libheif/run.py --compare-rust --case avif-decode --corpus /path/to/avif
```

Run the [HEIC](../heic-encode.zh-CN.md) and [AVIF](../avif-encode.zh-CN.md) encode comparisons separately. Both check complete file identity and compare PSNR and SSIM in the original RGB or planar YUV sample domain. FFmpeg independently decodes the extracted HEVC stream or the AVIF file. Use x265 build 199 or newer for paired HEIC tests with either dimension below 64. Local RGB input accepts JPEG, PNG and PPM files.

```sh
sudo apt-get install -y python3-numpy python3-pil ffmpeg
cargo build --release --locked -p heif-avif -p heif-heic --features bench,encode --examples
python3 benchmarks/libheif/run.py --compare-rust --case heic-encode --synthetic 1920x1080
python3 benchmarks/libheif/run.py --compare-rust --case heic-encode --rgb-dir /path/to/rgb
python3 benchmarks/libheif/run.py --compare-rust --case avif-encode --synthetic 1920x1080
python3 benchmarks/libheif/run.py --compare-rust --case avif-encode --rgb-dir /path/to/rgb
python3 benchmarks/libheif/run.py --compare-rust --case heic-encode --rgb-dir /path/to/rgb --lossless
python3 benchmarks/libheif/run.py --compare-rust --case avif-encode --input-format yuv420p10le \
  --size 1920x1080 --raw-input /path/to/frame.yuv --lossless
```

Use `--planar` for a new packed output, `--planar-into` for a caller-provided output or `--borrowed` for the callback view together with `--compare-rust` and an explicit decode `--case`. All three compare to libheif's native strided planes. The callback benchmark measures access to the image without downstream processing. Its Rust heap metric excludes the native decoder's frame.

To repeat [P6 suite one](../p6.zh-CN.md), [suite two](../p6-depth.zh-CN.md), [suite three](../p6-planes.zh-CN.md), [suite four](../p6-encode.zh-CN.md), [suite five](../p6-native.zh-CN.md), [suite six](../p6-buffers.zh-CN.md), [suite seven](../p6-12bit.zh-CN.md) or [suites eight and nine](../p6-encode12-wide.zh-CN.md), build both sets of workers above. Suites two through six need a 10-bit capable x265 build. Suite seven generates 12-bit fixtures with x265 and FFmpeg’s libaom AV1 encoder, and requires 12-bit support in both decoders. Choose an available logical CPU and fresh output directories. All suites use generated images.

```sh
taskset -c 1 python3 benchmarks/libheif/p6.py --output bench-results/p6
taskset -c 1 python3 benchmarks/libheif/p6.py --suite second --tail-runs 101 --output bench-results/p6-depth
taskset -c 1 python3 benchmarks/libheif/p6.py --suite third --output bench-results/p6-planes
taskset -c 1 python3 benchmarks/libheif/p6.py --suite fourth --output bench-results/p6-encode
taskset -c 1 python3 benchmarks/libheif/p6.py --suite fifth-encode --output bench-results/p6-native
taskset -c 1 python3 benchmarks/libheif/p6.py --suite fifth-decode --output bench-results/p6-heic444
taskset -c 1 python3 benchmarks/libheif/p6.py --suite sixth-encode --output bench-results/p6-in-place
taskset -c 1 python3 benchmarks/libheif/p6.py --suite sixth-decode --output bench-results/p6-planar-into
taskset -c 1 python3 benchmarks/libheif/p6.py --suite seventh-decode --output bench-results/p6-12bit
taskset -c 1 python3 benchmarks/libheif/p6.py --suite eighth-encode --output bench-results/p6-encode12
taskset -c 1 python3 benchmarks/libheif/p6.py --suite ninth-decode --output bench-results/p6-wide
```

Suite five checks native 8/10-bit monochrome, 4:2:2 and 4:4:4 encoding at quality 80 and in lossless mode. It times HEIC 4:4:4 decoding separately. At low quality, libde265 and FFmpeg can disagree on chroma for identical HEIC 4:4:4 files. The paired benchmark stops on any such mismatch.

Suite six compares read-only and in-place HEIC input on odd-sized images, and newly allocated and reusable packed output for HEIC and AVIF. `--in-place` requires native HEIC input. The Rust worker provisions and touches the caller's buffer before timing the core. Each trial reports its capacity and setup cost separately. A zero core heap figure still requires memory for the caller's buffer and the decoder frame.

Suite seven covers 12-bit HEIC and AVIF decoding. It measures RGB8, allocated planes, caller-provided planes and borrowed rows separately. The second batch reverses the four output modes per input. Use `--cpus 1,2,3,4` in place of `taskset` to distribute different inputs across available logical CPUs while keeping all variants of one file on the same CPU.

Suite eight compares 12-bit native encoding at Q80 and lossless, including the HEIC in-place path. Suite nine compares wide RGB and opaque RGBA outputs in both byte orders. Both suites need 12-bit capable backends.

For in-memory collection indexing, run `python3 benchmarks/libheif/index.py --output target/index-results` after building the reference and release examples. Optionally pin one logical CPU with `--cpu`. This checks the primary ID, top-level IDs and per-image relationship counts before reporting the latency and peak live heap of the queries. The timing excludes image encoding and decoding.

For transparent pictures, use `--compare-rust` with one `--case` and either `--rgba` or `--alpha-plane yuv420p10le`. The [P7 suite](../../benchmarks/libheif/p7.py) measures both codecs and reports owned, reusable and borrowed native outputs separately. Use `--owned-alpha-only` for the [high-depth owned output benchmarks](../owned-alpha.zh-CN.md), then repeat with `--hd` for 1080p. The [full transparent image report](../alpha-full.zh-CN.md) covers both suites without output filters.

Use `--end-to-end` for a wall-time and RSS diagnostic, or `--compare-codecs` for a [direct codec comparison](../codecs.zh-CN.md). Neither diagnostic sets performance targets.

## Direction

- Keep container parsing, item references, pixel layout, transforms, scheduling and serialization in Rust. Isolate native codec adapters from the safe core.
- Start with HEIC via libde265 and x265, and AVIF via dav1d and libaom. Version, configuration, output quality and CPU budget must match the reference when comparing implementations.
- Evaluate HEIC and AVIF decoding separately. Target **at least 2.0× faster work outside the native decoder and 30% lower peak process RSS**. Keep input, codecs and output in the memory measurement. Record full decode time without a pass threshold. Keep dav1d unchanged. Separate working-heap diagnostics can exclude output bytes.
- Check encoding for interoperability, image quality and file size. Encoding speed and memory are tracked separately without a pass threshold.
