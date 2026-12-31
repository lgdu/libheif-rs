// SPDX-License-Identifier: LGPL-3.0-or-later
// Compile this client both as C and as C++ using headers from each release.
// The runtime is always either libheif 1.23.7 or the replacement library.
#include <assert.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#ifdef __cplusplus
#include <memory>
#include <stdexcept>
#include <string>
#include <libheif/heif_cxx.h>
#else
#include <libheif/heif.h>
#endif
#include <libheif/heif_plugin.h>

static uint64_t visible(const uint8_t *p, int stride, int w, int h) {
    assert(p && w > 0 && h > 0 && stride >= 4 * w);
    uint64_t sum = UINT64_C(14695981039346656037);
    for (int y = 0; y < h; y++)
        for (int x = 0; x < w * 4; x++)
            sum = (sum ^ p[stride * y + x]) * UINT64_C(1099511628211);
    return sum;
}
static void report(const char *lang, int codec, int ignore, int w, int h, uint64_t hash) {
    printf("%s,%s,%d,%zu,%zu,%zu,%zu,%zu,%d,%d,%d,%d,%016llx\n", lang, LIBHEIF_VERSION, OPTIONS_VERSION,
           sizeof(struct heif_decoding_options), sizeof(struct heif_reader),
           sizeof(struct heif_decoder_plugin), sizeof(struct heif_encoder_plugin),
           sizeof(struct heif_error), codec, ignore, w, h, (unsigned long long)hash);
}
#ifdef __cplusplus
static heif::ImageHandle read_old(const char *path) {
    heif::Context c;
    c.read_from_file(path);
    return c.get_primary_image_handle();
}
#endif
static void decode(const char *path, int codec) {
#ifdef __cplusplus
    heif::ImageHandle owner = read_old(path);
    auto h = owner.get_raw_image_handle();
    const heif::Image ref = owner.decode_image(heif_colorspace_RGB, heif_chroma_interleaved_RGBA);
    int stride = 0;
    const uint8_t *data = ref.get_plane(heif_channel_interleaved, &stride);
    int width = ref.get_width(heif_channel_interleaved);
    int height = ref.get_height(heif_channel_interleaved);
    report("C++", codec, 0, width, height, visible(data, stride, width, height));
#else
    struct heif_context *ctx = heif_context_alloc();
    assert(ctx && !heif_context_read_from_file(ctx, path, NULL).code);
    struct heif_image_handle *h = NULL;
    assert(!heif_context_get_primary_image_handle(ctx, &h).code && h);
    heif_context_free(ctx);
#endif
    for (int ignore = 0; ignore < 2; ignore++) {
        struct heif_decoding_options *live = heif_decoding_options_alloc();
        assert(live && live->version >= OPTIONS_VERSION);
        struct heif_decoding_options *opts = (struct heif_decoding_options *)malloc(sizeof(*opts));
        assert(opts);
        memcpy(opts, live, sizeof(*opts));
        opts->version = OPTIONS_VERSION;
        opts->strict_decoding = 1;
        opts->ignore_transformations = (uint8_t)ignore;
        opts->decoder_id = codec ? "dav1d" : "libde265";
        unsigned char saved[sizeof(*opts)];
        memcpy(saved, opts, sizeof(*opts));
        struct heif_image *img = NULL;
        struct heif_error e =
            heif_decode_image(h, &img, heif_colorspace_RGB, heif_chroma_interleaved_RGBA, opts);
        assert(!e.code && img && !memcmp(saved, opts, sizeof(*opts)));
        free(opts);
        heif_decoding_options_free(live);
        int s = 0;
        const uint8_t *p = heif_image_get_plane_readonly(img, heif_channel_interleaved, &s);
        int w = heif_image_get_width(img, heif_channel_interleaved);
        int lines = heif_image_get_height(img, heif_channel_interleaved);
#ifdef __cplusplus
        const char *consumer = "C++/options";
#else
        const char *consumer = "C";
#endif
        report(consumer, codec, ignore, w, lines, visible(p, s, w, lines));
        heif_image_release(img);
    }
#ifndef __cplusplus
    heif_image_handle_release(h);
#endif
}
int main(int argc, char **argv) {
    assert(argc == 3 && heif_get_version_number() == 0x01170700);
    assert(!heif_init(NULL).code);
    decode(argv[1], 0);
    decode(argv[2], 1);
    heif_deinit();
}
