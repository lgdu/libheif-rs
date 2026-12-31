// SPDX-License-Identifier: LGPL-3.0-or-later
// Feed one complete Annex B access unit directly to the decoder's public C API.
#include <libde265/de265.h>
#include <cassert>
#include <cstdio>
#include <cstdlib>
#include <iostream>
#include <iterator>
#include <vector>

int main(int argc, char **argv) {
    assert(argc == 4 && de265_get_version_number() == 0x01010300);
    const int width = std::atoi(argv[1]), height = std::atoi(argv[2]), depth = std::atoi(argv[3]);
    std::vector<char> data{std::istreambuf_iterator<char>(std::cin), std::istreambuf_iterator<char>()};
    auto *ctx = de265_new_decoder();
    assert(ctx && !data.empty() && data.size() < 1048576);
    assert(de265_push_data(ctx, data.data(), data.size(), 0, nullptr) == DE265_OK);
    assert(de265_flush_data(ctx) == DE265_OK);
    int more = 1;
    for (int i = 0; i < 64 && more; ++i) {
        assert(de265_isOK(de265_decode(ctx, &more)));
        auto *img = de265_peek_next_picture(ctx);
        if (!img) continue;
        assert(de265_get_chroma_format(img) == de265_chroma_444);
        for (int channel = 0; channel < 3; ++channel) {
            assert(de265_get_image_width(img, channel) >= width);
            assert(de265_get_image_height(img, channel) >= height);
            assert(de265_get_bits_per_pixel(img, channel) == depth);
            int stride = 0;
            const auto *src = de265_get_image_plane(img, channel, &stride);
            const size_t bytes = size_t(width) * ((depth + 7) / 8);
            assert(src && stride >= int(bytes));
            for (int y = 0; y < height; ++y)
                assert(std::fwrite(src + y * stride, 1, bytes, stdout) == bytes);
        }
        de265_release_next_picture(ctx);
        de265_free_decoder(ctx);
        return 0;
    }
    de265_free_decoder(ctx);
    return 1;
}
