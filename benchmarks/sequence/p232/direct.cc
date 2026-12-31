// SPDX-License-Identifier: LGPL-3.0-or-later
// Replay the FATE IDR pictures or complete IDR/P pairs without a demuxer or an application buffer pool.
#include <libde265/de265.h>

#include <cassert>
#include <cstdio>
#include <cstring>
#include <fstream>
#include <iterator>
#include <vector>

static void picture(de265_decoder_context *ctx, const char *path, int height, int count) {
    std::ifstream stream(path, std::ios::binary);
    std::vector<char> data{std::istreambuf_iterator<char>(stream), std::istreambuf_iterator<char>()};
    assert(!data.empty() && data.size() < 32768);
    assert(de265_push_data(ctx, data.data(), static_cast<int>(data.size()), 0, nullptr) == DE265_OK);
    assert(de265_flush_data(ctx) == DE265_OK);
    int more = 1, images = 0;
    for (int i = 0; i < 64 && more; ++i) {
        assert(de265_isOK(de265_decode(ctx, &more)));
        while (const auto *img = de265_peek_next_picture(ctx)) {
            ++images;
            assert(de265_get_chroma_format(img) == de265_chroma_420);
            for (int c = 0; c < 3; ++c) {
                const int w = c ? 64 : 128, h = c ? height / 2 : height;
                assert(de265_get_image_width(img, c) == w);
                assert(de265_get_image_height(img, c) == h);
                assert(de265_get_bits_per_pixel(img, c) == 8);
                int stride = 0;
                const auto *src = de265_get_image_plane(img, c, &stride);
                assert(src && stride >= w);
                for (int y = 0; y < h; ++y)
                    assert(std::fwrite(src + stride * y, 1, w, stdout) == static_cast<size_t>(w));
            }
            de265_release_next_picture(ctx);
        }
    }
    assert(images == count && !more);
}

int main(int argc, char **argv) {
    assert((argc == 3 || (argc == 4 && !std::strcmp(argv[3], "2"))) && de265_get_version_number() == 0x01010300);
    const int count = argc == 4 ? 2 : 1;
    for (int threads : {0, 2}) {
        auto *ctx = de265_new_decoder();
        assert(ctx);
        if (threads) assert(de265_start_worker_threads(ctx, threads) == DE265_OK);
        for (int i = 0; i < 16; ++i) {
            picture(ctx, argv[1], 128, count);
            de265_reset(ctx);
            picture(ctx, argv[2], 256, count);
            de265_reset(ctx);
        }
        de265_free_decoder(ctx);
    }
}
