// SPDX-License-Identifier: LGPL-3.0-or-later
// Independent libheif writer, and per-handle read order with explicit components.
#include "../author.h"
#include <libheif/heif_components.h>
static heif_image *make(int tile, int variant) {
    heif_image *im = NULL;
    const int rgb = variant >= 10;
    if (rgb)
        variant -= 10;
    OK(heif_image_create(16, 16, rgb ? heif_colorspace_RGB : heif_colorspace_custom,
                         rgb ? heif_chroma_444 : heif_chroma_planar, &im));
    for (int c = 0; c < (rgb ? 3 : 2); c++) {
        int type = rgb ? 4 + c : 8 + c, fmt = 0, bits = 32;
        if (c == 1 && tile == 1) {
            if (variant <= 3)
                fmt = variant;
            if (variant == 2)
                bits = 64;
            if (variant == 4)
                bits = 16;
            if (variant == 5)
                type = 10;
        }
        uint32_t id = 0;
        OK(heif_image_add_component(im, 16, 16, type, fmt, bits, &id));
        size_t stride = 0;
        uint8_t *p = heif_image_get_component(im, id, &stride);
        assert(p && stride >= (size_t)16 * (bits / 8));
        for (int y = 0; y < 16; y++)
            for (int x = 0; x < 16; x++) {
                uint32_t index = 1000 * tile + 100 * c + 16 * y + x;
                uint8_t *at = p + stride * y + x * (bits / 8);
                if (bits == 16) {
                    uint16_t n = index;
                    memcpy(at, &n, 2);
                } else if (fmt == 1 || fmt == 2) {
                    float v[2] = {(float)index / 16, -(float)index / 32};
                    memcpy(at, v, bits / 8);
                } else
                    memcpy(at, &index, 4);
            }
    }
    return im;
}

static void encode(const char *file, int variant) {
    heif_image *ims[4];
    for (int k = 0; k < 4; k++)
        ims[k] = make(k, variant);
    heif_context *ctx = heif_context_alloc();
    heif_encoder *e = NULL;
    OK(heif_context_get_encoder_for_format(ctx, heif_compression_uncompressed, &e));
    heif_image_handle *h = NULL;
    heif_error err = heif_context_encode_grid(ctx, ims, 2, 2, e, NULL, &h);
    if (!err.code)
        err = heif_context_write_to_file(ctx, file);
    printf("%d/%d\n", err.code, err.subcode);
    if (h)
        heif_image_handle_release(h);
    heif_encoder_release(e);
    heif_context_free(ctx);
    for (int k = 0; k < 4; k++)
        heif_image_release(ims[k]);
}

static void inspect(const char *file, const char *order) {
    heif_context *ctx = heif_context_alloc();
    heif_image_handle *h = NULL;
    heif_context_set_max_decoding_threads(ctx, 0);
    heif_error err = heif_context_read_from_file(ctx, file, NULL);
    printf("%d/%d", err.code, err.subcode);
    if (!err.code)
        err = heif_context_get_primary_image_handle(ctx, &h);
    printf(",%d/%d", err.code, err.subcode);
    if (!err.code)
        for (const char *p = order; *p; p++) {
            int n = *p - '0';
            heif_image *im = NULL;
            err = n == 4 ? heif_decode_image(h, &im, heif_colorspace_undefined, heif_chroma_undefined, NULL)
                         : heif_image_handle_decode_image_tile(h, &im, heif_colorspace_undefined,
                                                               heif_chroma_undefined, NULL, n % 2, n / 2);
            printf(",%d/%d", err.code, err.subcode);
            if (!err.code) {
                uint32_t ids[4], count = heif_image_get_number_of_used_components(im);
                assert(count <= 4);
                heif_image_get_used_component_ids(im, ids);
                for (uint32_t i = 0; i < count; i++) {
                    uint32_t id = ids[i], bits = heif_image_get_component_bits_per_pixel(im, id);
                    uint32_t w = heif_image_get_component_width(im, id),
                             height = heif_image_get_component_height(im, id);
                    printf(" %u:%u:%d:%u:%ux%u", id, heif_image_get_component_type(im, id),
                           heif_image_get_component_datatype(im, id), bits, w, height);
                    size_t stride = 0;
                    const uint8_t *src = heif_image_get_component_readonly(im, id, &stride);
                    assert(src && stride >= w * bits / 8);
                    uint64_t hash = 14695981039346656037ULL;
                    for (uint32_t y = 0; y < height; y++)
                        for (size_t x = 0; x < w * bits / 8; x++)
                            hash = (hash ^ src[stride * y + x]) * 1099511628211ULL;
                    printf(":%016llx", (unsigned long long)hash);
                }
            }
            if (im)
                heif_image_release(im);
        }
    puts("");
    if (h)
        heif_image_handle_release(h);
    heif_context_free(ctx);
}
int main(int argc, char **argv) {
    assert(argc == 5);
    init(argv[1]);
    if (!strcmp(argv[2], "write"))
        encode(argv[3], atoi(argv[4]));
    else
        inspect(argv[3], argv[4]);
    heif_deinit();
}
