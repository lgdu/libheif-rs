// SPDX-License-Identifier: LGPL-3.0-or-later
// Same unmodified C executable loads the reference or the Rust library.
#include <libheif/heif.h>
#include <libheif/heif_sequences.h>
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

int main(int argc, char **argv) {
    assert(argc == 2 || (argc == 3 && !strcmp(argv[2], "native")));
    const int native = argc == 3;
    heif_context *ctx = heif_context_alloc();
    assert(ctx);
    heif_error error = heif_context_read_from_file(ctx, argv[1], NULL);
    if (error.code) {
        printf("read %d/%d\n", error.code, error.subcode);
        heif_context_free(ctx);
        return 0;
    }
    heif_track *video = heif_context_get_track(ctx, 1);
    if (!video) {
        printf("no-track\n");
        heif_context_free(ctx);
        return 0;
    }
    heif_decoding_options *opts = heif_decoding_options_alloc();
    assert(opts);
    if (native) {
        opts->decoder_id = "ffmpeg";
        opts->num_codec_threads = 1;
        opts->output_image_nclx_profile_passthrough = 1;
    }
    unsigned scale = heif_track_get_timescale(video);
    for (int index = 0; index < (native ? 256 : 128); index++) {
        heif_image *img = NULL;
        error = heif_track_decode_next_image(video, &img,
            native ? heif_colorspace_undefined : heif_colorspace_YCbCr,
            native ? heif_chroma_undefined : heif_chroma_420, opts);
        if (error.code || !img) {
            if (error.code == heif_error_End_of_sequence)
                printf("end\n");
            else
                printf("decode %d/%d\n", error.code, error.subcode);
            break;
        }
        int w = heif_image_get_width(img, heif_channel_Y);
        int h = heif_image_get_height(img, heif_channel_Y);
        int depth = heif_image_get_bits_per_pixel_range(img, heif_channel_Y);
        assert(w > 0 && h > 0 && w <= 1280 && h <= 720 && (depth == 8 || depth == 10));
        printf("image %u %u %d %d %d\n", scale, heif_image_get_duration(img), w, h, depth);
        for (int i = 0; i < 3; i++) {
            enum heif_channel c = i == 0 ? heif_channel_Y : i == 1 ? heif_channel_Cb : heif_channel_Cr;
            size_t stride;
            const uint8_t *p = heif_image_get_plane_readonly2(img, c, &stride);
            int height = heif_image_get_height(img, c);
            size_t bytes = (size_t)(i ? w / 2 : w) * (depth > 8 ? 2u : 1u);
            assert(p && stride >= bytes && heif_image_get_width(img, c) == (i ? w / 2 : w) &&
                   height == (i ? h / 2 : h));
            for (int y = 0; y < height; y++)
                assert(fwrite(p + (size_t)y * stride, 1, bytes, stdout) == bytes);
        }
        heif_image_release(img);
    }
    heif_decoding_options_free(opts);
    heif_track_release(video);
    heif_context_free(ctx);
    return 0;
}
