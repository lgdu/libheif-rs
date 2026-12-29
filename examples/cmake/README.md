# Link a C application to both Linux libraries

Use Ubuntu 24.04, CMake 3.21+ and the x86-64 or ARM64 Linux SDK built
from main. Check that the unpacked directory contains `select-decoder.c`,
`lib/libheif.a` and `lib/libheif.so.1`. The older v0.1.0 release packages
only shipped the shared library.

From the repository root, point the example at your SDK and two images.

```sh
sudo apt-get install build-essential cmake pkg-config libx265-dev libdav1d-dev libaom-dev
cmake -S examples/cmake -B build/clients -DCMAKE_BUILD_TYPE=Release \
  -DHEIF_SDK="/absolute/path/to/unpacked-sdk" \
  -DHEIC_SAMPLE="/absolute/path/to/image.heic" \
  -DAVIF_SAMPLE="/absolute/path/to/image.avif"
cmake --build build/clients --parallel 2
ctest --test-dir build/clients -V
```

`read-shared` uses `libheif::heif`. `read-static` uses
`libheif::heif_static`. The latter still links the external codecs.
CTest runs `ldd` on these two locally built programs, verifies the paths
of libheif and the bundled HEVC decoder, then compares each image's
dimensions and visible RGBA8 pixel hashes. Each pair should agree.
The check covers ordinary primary image decoding, including Alpha.
It does not check HDR display output.

If a different library loads, check `LD_LIBRARY_PATH` and rerun with a
clean build directory. The example sets search paths for the build tree.
When deploying your own program, keep the SDK's library directories
together and configure the install-time runtime paths for your layout.
