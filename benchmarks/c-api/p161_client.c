// SPDX-License-Identifier: LGPL-3.0-or-later
// Consumers such as ImageMagick tighten the context limit even on valid Grids.
#include <libheif/heif.h>
#include <assert.h>
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>

static uint64_t run(const char *path, int side, int threads) {
    heif_context *c = heif_context_alloc();
    assert(c);
    heif_context_set_maximum_image_size_limit(c, side);
    heif_context_set_max_decoding_threads(c, threads);
    heif_image_handle *h = NULL;
    heif_image *image = NULL;
    heif_error e = heif_context_read_from_file(c, path, NULL);
    if (!e.code) e = heif_context_get_primary_image_handle(c, &h);
    if (!e.code) e = heif_decode_image(h, &image, heif_colorspace_RGB,
                                       heif_chroma_interleaved_RGBA, NULL);
    if (h) heif_image_handle_release(h);
    heif_context_free(c);
    if (side == 1) {
        assert(e.code && !image);
        return 0;
    }
    if (e.code) fprintf(stderr, "%s %d/%d %s\n", path, e.code, e.subcode, e.message);
    assert(!e.code && image);
    const int w = heif_image_get_primary_width(image);
    const int height = heif_image_get_primary_height(image);
    int stride = 0;
    const uint8_t *p = heif_image_get_plane_readonly(image, heif_channel_interleaved, &stride);
    assert(w > 0 && height > 0 && p && stride >= 4 * w);
    uint64_t hash = UINT64_C(14695981039346656037);
    for (int y = 0; y < height; y++)
        for (int x = 0; x < 4*w; x++)
            hash = (hash ^ p[(size_t)y * stride + x]) * UINT64_C(1099511628211);
    printf("%d %dx%d %016" PRIx64 "\n", threads, w, height, hash);
    heif_image_release(image);
    return hash;
}

int main(int argc, char **argv) {
    assert(argc >= 2);
    assert(heif_get_version_number() == LIBHEIF_NUMERIC_VERSION);
    for (int i = 1; i < argc; ++i) {
        assert(!heif_init(NULL).code);
        run(argv[i], 1, 1);
        uint64_t a = run(argv[i], 8192, 1);
        assert(a == run(argv[i], 8192, 2));
        heif_deinit();
    }
    return 0;
}
