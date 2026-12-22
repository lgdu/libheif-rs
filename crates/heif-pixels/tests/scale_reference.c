// SPDX-License-Identifier: LGPL-3.0-or-later
// Read one tightly packed synthetic image, scale it with the pinned C API
// and return only visible samples. Invoked by tests/scale.rs.
#include <libheif/heif.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static void check(struct heif_error err) {
    if (err.code != heif_error_Ok) {
        fprintf(stderr, "%s\n", err.message);
        exit(1);
    }
}

static void transfer(struct heif_image *image, enum heif_channel channel,
                     int width, int height, int depth, int input) {
    if (input) check(heif_image_add_plane_safe(image, channel, width, height, depth, NULL));
    size_t stride;
    uint8_t *data = heif_image_get_plane2(image, channel, &stride);
    const size_t bytes = channel == heif_channel_interleaved ? 3 : depth == 8 ? 1 : 2;
    const size_t pitch = width * bytes;
    if (!data || stride < pitch || heif_image_get_width(image, channel) != width ||
        heif_image_get_height(image, channel) != height ||
        heif_image_get_bits_per_pixel_range(image, channel) != depth) exit(2);
    for (int y = 0; y < height; y++) {
        uint8_t *row = data + y * stride;
        if (input && fread(row, 1, pitch, stdin) != pitch) exit(3);
        // Rust owns little-endian words, libheif uses native byte order.
        const uint16_t one = 1;
        if (bytes == 2 && *(const uint8_t *)&one == 0) {
            for (size_t x = 0; x < pitch; x += 2) {
                uint8_t first = row[x];
                row[x] = row[x + 1];
                row[x + 1] = first;
            }
        }
        if (!input && fwrite(row, 1, pitch, stdout) != pitch) exit(4);
    }
}

int main(int argc, char **argv) {
    if (argc != 7 || strcmp(heif_get_version(), "1.23.7")) return 5;
    const int layout = atoi(argv[1]), depth = atoi(argv[2]);
    const int w = atoi(argv[3]), h = atoi(argv[4]), tw = atoi(argv[5]), th = atoi(argv[6]);
    const enum heif_chroma chroma[] = {heif_chroma_monochrome, heif_chroma_420, heif_chroma_422,
                                      heif_chroma_444, heif_chroma_interleaved_RGB};
    if (layout < 0 || layout > 4 || w < 1 || h < 1 || tw < 1 || th < 1 ||
        w > 4096 || h > 4096 || tw > 4096 || th > 4096) return 6;
    const enum heif_colorspace space = layout == 0 ? heif_colorspace_monochrome :
        layout == 4 ? heif_colorspace_RGB : heif_colorspace_YCbCr;
    check(heif_init(NULL));
    struct heif_image *input, *output;
    check(heif_image_create(w, h, space, chroma[layout], &input));
    for (int i = 0; i < 2; i++) {
        if (i) check(heif_image_scale_image(input, &output, tw, th, NULL));
        struct heif_image *image = i ? output : input;
        const int width = i ? tw : w, height = i ? th : h;
        transfer(image, layout == 4 ? heif_channel_interleaved : heif_channel_Y,
                 width, height, depth, !i);
        if (space == heif_colorspace_YCbCr) {
            const int cw = layout == 3 ? width : (width + 1) / 2;
            const int ch = layout == 1 ? (height + 1) / 2 : height;
            transfer(image, heif_channel_Cb, cw, ch, depth, !i);
            transfer(image, heif_channel_Cr, cw, ch, depth, !i);
        }
    }
    heif_image_release(output);
    heif_image_release(input);
    heif_deinit();
    return 0;
}
