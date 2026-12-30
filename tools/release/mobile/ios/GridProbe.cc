// SPDX-License-Identifier: LGPL-3.0-or-later
// A C++ consumer inside the app sandbox as well as the command-line consumer.
#include "GridProbe.h"
#include <libheif/heif_cxx.h>
#include <cstdint>

static bool check_grid(const char *path) {
    heif::Context context;
    context.read_from_file(path);
    auto image = context.get_primary_image_handle().decode_image(
        heif_colorspace_RGB, heif_chroma_interleaved_RGBA);
    const auto channel = heif_channel_interleaved;
    int stride = 0;
    const auto *data = image.get_plane(channel, &stride);
    const int width = image.get_width(channel), height = image.get_height(channel);
    if (!data || width != 8064 || height != 6048 || stride < width * 4)
        return false;
    uint64_t hash = UINT64_C(14695981039346656037);
    for (int y = 0; y < height; ++y)
        for (int x = 0; x < 4 * width; ++x)
            hash = (hash ^ data[size_t(y) * stride + x]) * UINT64_C(1099511628211);
    return hash == UINT64_C(0x100fa22a39ccee22);
}

int heif_probe_cpp(const char *path) {
    if (heif_error_success.code || heif_init(nullptr).code)
        return 2;
    bool ok = false;
    try {
        ok = check_grid(path);
    } catch (...) {
        // Never let C++ exceptions cross the Swift boundary.
    }
    heif_deinit();
    return ok ? 0 : 1;
}
