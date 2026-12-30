// SPDX-License-Identifier: LGPL-3.0-or-later
// Dump native precision independently of the RGBA conversion selected by the reader.
#include <libheif/heif.h>
#include <assert.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

static void check(heif_error err) {
    if (err.code) {
        fprintf(stderr, "%d/%d %s\n", err.code, err.subcode, err.message);
        exit(1);
    }
}

static void dump(const heif_image_handle *handle, enum heif_channel channel) {
    heif_image *image = NULL;
    check(heif_decode_image(handle, &image, heif_colorspace_undefined, heif_chroma_undefined, NULL));
    int w = heif_image_get_width(image, channel), h = heif_image_get_height(image, channel);
    int bits = heif_image_get_bits_per_pixel_range(image, channel);
    int stride = 0;
    const uint8_t *data = heif_image_get_plane_readonly(image, channel, &stride);
    assert(w > 0 && h > 0 && data && (bits == 8 || bits == 10 || bits == 12));
    size_t bytes = (size_t)w * (bits == 8 ? 1u : 2u);
    assert(stride > 0 && (size_t)stride >= bytes);
    printf("%d,%d,%d\n", w, h, bits);
    for (int y = 0; y < h; y++) {
        if (fwrite(data + (size_t)y * stride, 1, bytes, stdout) != bytes)
            exit(1);
    }
    heif_image_release(image);
}

int main(int argc, char **argv) {
    check(heif_init(NULL));
    for (int i = 1; i < argc; i++) {
        heif_context *ctx = heif_context_alloc();
        heif_image_handle *base = NULL, *mask = NULL;
        heif_item_id id;
        check(heif_context_read_from_file(ctx, argv[i], NULL));
        check(heif_context_get_primary_image_handle(ctx, &base));
        assert(heif_image_handle_has_alpha_channel(base));
        printf("%d\n", heif_image_handle_is_premultiplied_alpha(base));
        assert(heif_image_handle_get_number_of_auxiliary_images(base, 0) == 1);
        assert(heif_image_handle_get_list_of_auxiliary_image_IDs(base, 0, &id, 1) == 1);
        check(heif_image_handle_get_auxiliary_image_handle(base, id, &mask));
        dump(mask, heif_channel_Y);
        dump(base, heif_channel_Alpha);
        heif_image_handle_release(mask);
        heif_image_handle_release(base);
        heif_context_free(ctx);
    }
    heif_deinit();
    return ferror(stdout) != 0;
}
