# libheif-rs Linux SDK

The Ubuntu 24.04 SDKs for x86-64 and ARM64 include both the shared library
(`lib/libheif.so.1`) and the static archive (`lib/libheif.a`) starting with
v0.2.0. Each SDK ships headers, CMake targets and pkg-config files.
Download the archive for your machine and `SHA256SUMS` from the same release.

```sh
sdk="libheif-rs-0.2.0-linux-$(uname -m)-gnu-sdk"
grep -F "  $sdk.tar.gz" SHA256SUMS | sha256sum --check
tar -xzf "$sdk.tar.gz"
cd "$sdk"
```

The HEIC decoder is the bundled **libde265-rs v0.1.2**. Keep the SDK directory
intact. Use a fresh process and an application-local path. The binary implements
the stable libheif 1.23.7 C ABI on 64-bit Linux with glibc. See BUILD.txt for
the SDK version and COMMIT for the libheif-rs source revision.

On Ubuntu 24.04 install `libdav1d7` for decoding. The shared library loads
`libaom3` for AVIF encoding and `libx265-199` for HEIC encoding on the first
request for each encoder. Listing all encoders requests both. Install the
encoders you need before starting the process. An absent or incompatible
runtime leaves that encoder unavailable for the lifetime of this library
instance. Both decoders and the other encoder remain usable. The static
archive links both encoders directly. See NEEDED for startup dependencies
and BUILD.txt for the exact SONAMEs. Ubuntu builds use packed relative relocations
and require a glibc loader with RELR support (2.36 or later).
With the rustup toolchain, LLD groups common still-image functions on adjacent
pages in the shared library to reduce first-use page faults. BUILD.txt records
this as `still`. The static archive leaves placement to the application linker.
For the example, install a C compiler, pkg-config and binutils too.
Run these commands in the extracted SDK directory.

```sh
bash verify-sdk.sh
export PKG_CONFIG_PATH="$PWD/lib/pkgconfig"
cc select-decoder.c $(pkg-config --cflags --libs libheif) -Wl,-rpath,"$PWD/lib" -o select-decoder
./select-decoder
./select-decoder libde265 /path/to/image.heic
```

The SDK also includes **lib/libheif.a**. To link the Rust provider and
SharpYUV statically, install the development packages for x265, dav1d and
libaom, and select the archive explicitly. The external codecs remain separate.

```sh
cc select-decoder.c $(pkg-config --cflags --libs libheif-static) -o select-static
ldd ./select-static
./select-static libde265 /path/to/image.heic
```

`pkg-config --static libheif` adds private dependencies but leaves the choice
of provider to the linker. `libheif-static` names the archive directly. Its
link flags embed the current decoder directory as a runtime search path.
Relocate the SDK before linking, or adjust the application's runtime path
when deploying the companion library. For CMake, set `CMAKE_PREFIX_PATH` to
the SDK directory, use `find_package(libheif 1.23.7 CONFIG REQUIRED)`, then
link your target to `libheif::heif` or `libheif::heif_static`. When distributing
statically linked applications, review the relinking requirements in LICENSE.

The public decoder ID remains `libde265`. Both implementations report ABI
version 1.1.3 and share the SONAME `libde265.so.0`. RUNPATH locates the decoder
relative to libheif.so.1. Existing process mappings, LD_PRELOAD and
LD_LIBRARY_PATH can take priority. To opt into upstream libde265, start a
new process with its library directory first in LD_LIBRARY_PATH, then check
the actual path with `ldd ./select-decoder`. The verifier intentionally reports
a mismatch under that override. No global install or loader configuration is
required.

This SDK includes the LGPL-3.0-or-later library, upstream headers,
the unchanged decoder SDK with its notices, and its corresponding source
archive. See LICENSE, COPYING, COPYING.libheif and libde265-rs/NOTICE.
The `rust-dependencies` directory contains the locked Rust dependencies
and their license texts, including the LICENSE, NOTICE and PATENTS files for
sharpyuv-rs. Both alloc-stdlib and alloc-no-stdlib use the
Dropbox BSD-3-Clause license
in `rust-dependencies/alloc-no-stdlib-2.0.4/LICENSE`. See also the Rust
toolchain notices in `libde265-rs/toolchain-notices/rust`.

To rebuild from the same GitHub release, install Rust 1.85, Python 3.11+,
build-essential, cmake, curl, binutils, pkg-config, libx265-dev, libaom-dev,
libdav1d-dev, zlib1g-dev and libbrotli-dev. From the extracted project source,
run `HEIF_REVISION=$(cat /path/to/sdk/COMMIT) bash tools/release/linux-sdk.sh`.
A Git checkout uses HEAD by default. Downloads are verified against pinned
SHA-256 values. External libraries have their own
license terms. In particular, review x265's GPL or commercial license and
applicable codec patents before redistribution.
