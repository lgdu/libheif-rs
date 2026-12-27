// SPDX-License-Identifier: LGPL-3.0-or-later
// Inspect both actual dimg inputs to the ISO tone-map item, including hidden Grids.
#include <libheif/heif.h>
#include <libheif/heif_items.h>
#include <assert.h>
#include <stdio.h>
#include <stdint.h>
#include <inttypes.h>
#include <stdlib.h>

static void check(heif_error e) {
    if (e.code) {
        fprintf(stderr, "%d/%d %s\n", e.code, e.subcode, e.message);
        exit(1);
    }
}
static void digest(heif_context *ctx, heif_item_id id) {
    heif_image_handle *h = NULL;
    check(heif_context_get_image_handle(ctx, id, &h));
    heif_image *im = NULL;
    check(heif_decode_image(h, &im, heif_colorspace_RGB, heif_chroma_interleaved_RRGGBBAA_LE, NULL));
    int stride, w = heif_image_get_primary_width(im), height = heif_image_get_primary_height(im);
    int bits = heif_image_get_bits_per_pixel_range(im, heif_channel_interleaved);
    const uint8_t *p = heif_image_get_plane_readonly(im, heif_channel_interleaved, &stride);
    assert(p && w > 0 && height > 0 && stride >= 8*w);
    uint64_t hash = UINT64_C(14695981039346656037);
    for (int y = 0; y < height; ++y)
        for (int x = 0; x < w*8; ++x)
            hash = (hash ^ p[y*(size_t)stride+x]) * UINT64_C(1099511628211);
    printf(",%dx%d,%d,%016" PRIx64, w, height, bits, hash);
    heif_image_release(im);
    heif_image_handle_release(h);
}

static void inspect(const char *name) {
    heif_context *ctx = heif_context_alloc();
    check(heif_context_read_from_file(ctx, name, NULL));
    heif_item_id ids[40], primary = 0;
    check(heif_context_get_primary_image_ID(ctx, &primary));
    int count = heif_context_get_list_of_item_IDs(ctx, ids, 40);
    int pairs = 0;
    for (int i = 0; i < count; ++i) {
        if (heif_item_get_item_type(ctx, ids[i]) != heif_fourcc('t','m','a','p')) continue;
        uint32_t type;
        heif_item_id *inputs = NULL;
        size_t n = heif_context_get_item_references(ctx, ids[i], 0, &type, &inputs);
        assert(n == 2 && inputs && inputs[0] == primary && type == heif_fourcc('d','i','m','g'));
        printf("%s", name);
        digest(ctx, inputs[0]);
        digest(ctx, inputs[1]);
        puts("");
        heif_release_item_references(ctx, &inputs);
        ++pairs;
    }
    assert(pairs == 1);
    heif_context_free(ctx);
}
int main(int argc, char **argv) {
    check(heif_init(NULL));
    puts("file,base_size,base_bits,base_fnv64,gain_size,gain_bits,gain_fnv64");
    for (int i = 1; i < argc; ++i) inspect(argv[i]);
    heif_deinit();
}
