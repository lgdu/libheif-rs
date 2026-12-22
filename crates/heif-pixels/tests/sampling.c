// SPDX-License-Identifier: LGPL-3.0-or-later
// Exercise libheif's chroma_sampling.cc through the public decode API.
// The only input is the synthetic planar image from tests/sampling.rs.
#include <libheif/heif.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static void check(heif_error err) {
    if (err.code != heif_error_Ok) {
        fprintf(stderr, "%s\n", err.message);
        exit(1);
    }
}

static const heif_channel channels[] = {heif_channel_Y, heif_channel_Cb, heif_channel_Cr};

static void planes(heif_image *image, heif_chroma layout, int w, int h, int depth, int input) {
    const int bytes = depth > 8 ? 2 : 1;
    const uint16_t one = 1;
    for (int p = 0; p < 3; p++) {
        const int cw = p && layout != heif_chroma_444 ? (w + 1) / 2 : w;
        const int ch = p && layout == heif_chroma_420 ? (h + 1) / 2 : h;
        const heif_channel channel = channels[p];
        if (input) check(heif_image_add_plane_safe(image, channel, cw, ch, depth, NULL));
        size_t stride;
        uint8_t *data = heif_image_get_plane2(image, channel, &stride);
        if (!data || stride < (size_t)cw * bytes || heif_image_get_width(image, channel) != cw ||
            heif_image_get_height(image, channel) != ch ||
            heif_image_get_bits_per_pixel_range(image, channel) != depth) exit(2);
        for (int y = 0; y < ch; y++) {
            uint8_t *row = data + y * stride;
            // On an odd-width 444 -> 422 conversion the final U and V
            // samples aren't written by v1.23.7. Never read their storage.
            const int skip = !input && p && layout == heif_chroma_422 && w % 2 && y == ch - 1;
            const size_t n = (cw - skip) * bytes;
            if (input && fread(row, 1, n, stdin) != n) exit(3);
            if (bytes == 2 && *(const uint8_t *)&one == 0) {
                for (size_t x = 0; x < n; x += 2) {
                    uint8_t first = row[x];
                    row[x] = row[x + 1];
                    row[x + 1] = first;
                }
            }
            if (!input && fwrite(row, 1, n, stdout) != n) exit(4);
        }
    }
}

int main(int argc, char **argv) {
    if (argc != 6 || strcmp(heif_get_version(), "1.23.7")) return 5;
    const int w = atoi(argv[1]), h = atoi(argv[2]), depth = atoi(argv[3]);
    const int from = atoi(argv[4]), to = atoi(argv[5]);
    if (w < 1 || h < 1 || w > 4096 || h > 4096 ||
        from < 1 || from > 3 || to < 1 || to > 3 || ((from == 3) == (to == 3))) return 6;
    const char *chroma[] = {NULL, "420", "422", "444"};
    check(heif_init(NULL));
    heif_image *input;
    check(heif_image_create(w, h, heif_colorspace_YCbCr, (heif_chroma)from, &input));
    planes(input, (heif_chroma)from, w, h, depth, 1);
    heif_context *ctx = heif_context_alloc();
    heif_encoder *enc;
    check(heif_context_get_encoder_for_format(ctx, heif_compression_AV1, &enc));
    check(heif_encoder_set_lossless(enc, 1));
    check(heif_encoder_set_parameter_string(enc, "chroma", chroma[from]));
    check(heif_encoder_set_parameter_integer(enc, "threads", 1));
    check(heif_encoder_set_parameter_integer(enc, "speed", 6));
    check(heif_context_encode_image(ctx, input, enc, NULL, NULL));
    check(heif_context_write_to_file(ctx, "synthetic.avif"));
    heif_image_release(input);
    heif_encoder_release(enc);
    heif_context_free(ctx);

    ctx = heif_context_alloc();
    check(heif_context_read_from_file(ctx, "synthetic.avif", NULL));
    heif_image_handle *handle;
    check(heif_context_get_primary_image_handle(ctx, &handle));
    heif_decoding_options *options = heif_decoding_options_alloc();
    options->num_codec_threads = 1;
    options->output_image_nclx_profile_passthrough = 1;
    options->color_conversion_options.only_use_preferred_chroma_algorithm = 1;
    options->color_conversion_options.preferred_chroma_upsampling_algorithm = heif_chroma_upsampling_bilinear;
    options->color_conversion_options.preferred_chroma_downsampling_algorithm = heif_chroma_downsampling_average;
    heif_image *output;
    check(heif_decode_image(handle, &output, heif_colorspace_YCbCr, (heif_chroma)to, options));
    if (heif_image_get_chroma_format(output) != (heif_chroma)to) return 7;
    planes(output, (heif_chroma)to, w, h, depth, 0);
    heif_image_release(output);
    heif_decoding_options_free(options);
    heif_image_handle_release(handle);
    heif_context_free(ctx);
    heif_deinit();
    return 0;
}
