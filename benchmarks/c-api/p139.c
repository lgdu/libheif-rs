// SPDX-License-Identifier: LGPL-3.0-or-later
// Same upstream declarations for the dynamic providers and the installed static archive.
#include <libheif/heif.h>
#include <libheif/heif_items.h>
#include <assert.h>
#include <stdio.h>
#include <string.h>

#define OK(expr) do { heif_error result = (expr); if (result.code) { \
    fprintf(stderr, "%s: %d/%d %s\n", #expr, result.code, result.subcode, result.message); return 1; } } while (0)

static int pixel(int x, int y) { return (x * 37 + y * 13) & 255; }

int main(int argc, char **argv) {
    assert(argc == 3);
    OK(heif_init(NULL));
    heif_context *ctx = heif_context_alloc();
    assert(ctx);
    const heif_encoder_descriptor *descriptors[2];
    assert(heif_have_encoder_for_format(heif_compression_mask));
    assert(heif_get_encoder_descriptors(heif_compression_mask, "mask", descriptors, 2) == 1);
    assert(heif_encoder_descriptor_supports_lossy_compression(descriptors[0]));
    assert(heif_encoder_descriptor_supports_lossless_compression(descriptors[0]));
    heif_image *img = NULL;
    heif_image_handle *h = NULL;
    const int width = 67, height = 23;
    if (!strcmp(argv[1], "write")) {
        heif_encoder *enc = NULL;
        OK(heif_context_get_encoder(ctx, descriptors[0], &enc));
        assert(!strcmp(heif_encoder_get_name(enc), "mask"));
        OK(heif_encoder_set_lossless(enc, 1));
        OK(heif_image_create(width, height, heif_colorspace_monochrome, heif_chroma_monochrome, &img));
        OK(heif_image_add_plane(img, heif_channel_Y, width, height, 8));
        size_t stride;
        unsigned char *data = heif_image_get_plane2(img, heif_channel_Y, &stride);
        assert(data && stride >= (size_t)width);
        for (int y = 0; y < height; ++y)
            for (int x = 0; x < width; ++x) data[y*stride+x] = (unsigned char)pixel(x, y);
        OK(heif_context_encode_image(ctx, img, enc, NULL, &h));
        heif_encoder_release(enc);
        heif_image_release(img);
        OK(heif_context_write_to_file(ctx, argv[2]));
    } else {
        assert(!strcmp(argv[1], "read"));
        OK(heif_context_read_from_file(ctx, argv[2], NULL));
        OK(heif_context_get_primary_image_handle(ctx, &h));
        assert(heif_item_get_item_type(ctx, heif_image_handle_get_item_id(h)) == 0x6d736b69);
        OK(heif_decode_image(h, &img, heif_colorspace_monochrome, heif_chroma_monochrome, NULL));
        size_t stride;
        const unsigned char *data = heif_image_get_plane_readonly2(img, heif_channel_Y, &stride);
        assert(data && stride >= (size_t)width);
        assert(heif_image_get_width(img, heif_channel_Y) == width && heif_image_get_height(img, heif_channel_Y) == height);
        for (int y = 0; y < height; ++y)
            for (int x = 0; x < width; ++x) assert(data[y*stride+x] == pixel(x, y));
        heif_image_release(img);
    }
    assert(heif_image_handle_get_width(h) == width && heif_image_handle_get_height(h) == height);
    assert(heif_image_handle_get_luma_bits_per_pixel(h) == 8);
    heif_image_handle_release(h);
    heif_context_free(ctx);
    heif_deinit();
    return 0;
}
