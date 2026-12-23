# HEIC reference build

Official GitHub latest non-prereleases at test time were [libheif v1.23.7](https://github.com/strukturag/libheif/releases/tag/v1.23.7) and [libde265 v1.1.3](https://github.com/strukturag/libde265/releases/tag/v1.1.3). The release assets and digests are recorded in the JSON files. The HDR worker in `../reference.cc` uses both release libraries directly. It uses the public auxiliary and metadata APIs and implements the Apple compositor at the application level.

Use an empty directory containing the supplied scripts, GCC/G++, CMake, GNU make, pkg-config, Git, curl, Python 3 and the libheif-rs benchmark dependencies (x265, aom, dav1d). Use x265 4.1, libaom 3.12.1, dav1d 1.5.1, GCC 14.2.0, CMake 3.31.10 for matching versions. Use a clean Git checkout as shown here.

```sh
git clone https://github.com/lgdu/libheif-rs.git checkout
git -C checkout checkout --detach 6f3b2159a4eb0cfe2423c20897a951d99bd9f57c
bash build-release.sh
bash build-heif.sh
export LD_LIBRARY_PATH="$PWD/de265-install/lib"
python3 check-release.py
export LD_LIBRARY_PATH="$PWD/de265-install/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
checkout/target/libheif-bench/heif-worker info
```

Use the local libde265 1.1.3 header **and** runtime library. Avoid development overlays that also contain an older libde265 in the x265, dav1d or aom include paths. The verifier checks version macros in libheif's actual HEVC plugin build command, runtime versions and dependency paths. A cached official libheif 1.23.7 release tarball with the correct digest can be placed under `checkout/target/libheif-bench/` before running `build-heif.sh`.

Both libraries are CMake Release shared builds with `-O3 -DNDEBUG`. The libde265 CMake option `ENABLE_DECODER=OFF` omits the standalone `dec265` command-line tool. The library itself always includes the decoder. SIMD kernels are built with SSE4.1, AVX2 and AVX-512 F/BW compiler support and selected dynamically by the codec. The libheif script also creates separate metered workers, which are unnecessary for the uninstrumented full decode. Compare the release archive digests to verify the inputs. Binary hashes describe this one build and may vary with toolchain, build paths and environment.
