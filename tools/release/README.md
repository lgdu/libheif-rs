# libheif-rs Linux SDK

The HEIC decoder is the bundled **libde265-rs v0.1.2**. Keep the SDK directory
intact. Use a fresh process and an application-local path. The binary implements
the stable libheif 1.23.7 C ABI on 64-bit Linux with glibc. See BUILD.txt for
the SDK version and COMMIT for the libheif-rs source revision.

On Ubuntu 24.04 install the other runtime libraries with
`sudo apt-get install libx265-199 libdav1d7 libaom3`. Check NEEDED for the exact
SONAMEs. For the example, install a C compiler, pkg-config and binutils too.
Run these commands in the extracted SDK directory.

```sh
bash verify-sdk.sh
export PKG_CONFIG_PATH="$PWD/lib/pkgconfig"
cc select-decoder.c $(pkg-config --cflags --libs libheif) -Wl,-rpath,"$PWD/lib" -o select-decoder
./select-decoder
./select-decoder libde265 /path/to/image.heic
```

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
The `rust-dependencies` directory contains the six locked Rust dependencies
and their license texts. Both alloc-stdlib and alloc-no-stdlib use the
Dropbox BSD-3-Clause license
in `rust-dependencies/alloc-no-stdlib-2.0.4/LICENSE`. See also the Rust
toolchain notices in `libde265-rs/toolchain-notices/rust`.

To rebuild from the same GitHub release, install Rust 1.85, Python 3.11+,
build-essential, curl, binutils, pkg-config, libx265-dev, libaom-dev,
libdav1d-dev, zlib1g-dev and libbrotli-dev. From the extracted project source,
run `HEIF_REVISION=$(cat /path/to/sdk/COMMIT) bash tools/release/linux-sdk.sh`.
A Git checkout uses HEAD by default. Downloads are verified against pinned
SHA-256 values. External libraries have their own
license terms. In particular, review x265's GPL or commercial license and
applicable codec patents before redistribution.
