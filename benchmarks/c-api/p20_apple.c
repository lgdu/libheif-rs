// SPDX-License-Identifier: LGPL-3.0-or-later
// Compare the visible primary and its Apple gain auxiliary through libheif.
#include <libheif/heif.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define CHECK(call) do { heif_error e = (call); if (e.code) { \
    fprintf(stderr, "line %d (%d/%d) %s\n", __LINE__, e.code, e.subcode, e.message); exit(1); }} while (0)
#define EXPECT(x) do { if (!(x)) { fprintf(stderr, "line %d %s\n", __LINE__, #x); exit(1); }} while (0)

static void decode(heif_image_handle *h, int gain) {
    heif_image *image = NULL;
    const int width = heif_image_handle_get_width(h);
    const int height = heif_image_handle_get_height(h);
    EXPECT(width > 0 && height > 0);
    CHECK(heif_decode_image(h, &image, gain ? heif_colorspace_monochrome : heif_colorspace_RGB,
                            gain ? heif_chroma_monochrome : heif_chroma_interleaved_RGBA, NULL));
    heif_channel c = gain ? heif_channel_Y : heif_channel_interleaved;
    EXPECT(heif_image_get_width(image, c) == width && heif_image_get_height(image, c) == height);
    size_t stride = 0, bytes = (size_t)width * (gain ? 1 : 4);
    const uint8_t *p = heif_image_get_plane_readonly2(image, c, &stride);
    EXPECT(p && stride >= bytes && heif_image_get_bits_per_pixel_range(image, c) == 8);
    for (int i = 0; i < height; ++i) EXPECT(fwrite(p + i * stride, 1, bytes, stdout) == bytes);
    heif_image_release(image);
}

int main(int argc, char **argv) {
    if (argc != 3) return 2;
    CHECK(heif_init(NULL));
    heif_context *ctx = heif_context_alloc();
    EXPECT(ctx);
    heif_context_set_max_decoding_threads(ctx, atoi(argv[2]));
    CHECK(heif_context_read_from_file(ctx, argv[1], NULL));
    heif_image_handle *base = NULL, *gain = NULL;
    CHECK(heif_context_get_primary_image_handle(ctx, &base));
    int filter = LIBHEIF_AUX_IMAGE_FILTER_OMIT_ALPHA | LIBHEIF_AUX_IMAGE_FILTER_OMIT_DEPTH;
    heif_item_id id, xmp;
    EXPECT(heif_image_handle_get_number_of_auxiliary_images(base, filter) == 1);
    EXPECT(heif_image_handle_get_list_of_auxiliary_image_IDs(base, filter, &id, 1) == 1);
    CHECK(heif_image_handle_get_auxiliary_image_handle(base, id, &gain));
    const char *type = NULL;
    CHECK(heif_image_handle_get_auxiliary_type(gain, &type));
    EXPECT(type && !strcmp(type, "urn:com:apple:photo:2020:aux:hdrgainmap"));
    heif_image_handle_release_auxiliary_type(gain, &type);
    EXPECT(heif_image_handle_get_list_of_metadata_block_IDs(gain, "mime", &xmp, 1) == 1);
    size_t length = heif_image_handle_get_metadata_size(gain, xmp);
    EXPECT(length && length <= 65536);
    uint8_t *packet = malloc(length);
    EXPECT(packet);
    CHECK(heif_image_handle_get_metadata(gain, xmp, packet));
    printf("%u %d %d %zu\n", id, heif_image_handle_has_alpha_channel(base),
           heif_image_handle_is_premultiplied_alpha(base), length);
    EXPECT(fwrite(packet, 1, length, stdout) == length);
    free(packet);
    decode(gain, 1);
    decode(base, 0);
    heif_image_handle_release(gain);
    heif_image_handle_release(base);
    heif_context_free(ctx);
    heif_deinit();
    return 0;
}
