// SPDX-License-Identifier: LGPL-3.0-or-later
#pragma once
#include "../author.h"
#include <libheif/heif_sequences.h>

static heif_encoder *encoder(heif_context *ctx, const char *format) {
    heif_encoder *e = NULL;
    OK(heif_context_get_encoder_for_format(
        ctx, !strcmp(format, "heic") ? heif_compression_HEVC : heif_compression_AV1, &e));
    OK(heif_encoder_set_lossless(e, 1));
    return e;
}

static heif_image *raster(int width, int height, heif_chroma sampling, int bits, int alpha_bits, int seed) {
    heif_image *i = NULL;
    OK(heif_image_create(width, height,
                         sampling == heif_chroma_monochrome ? heif_colorspace_monochrome
                                                            : heif_colorspace_YCbCr,
                         sampling, &i));
    heif_channel order[] = {heif_channel_Y, heif_channel_Cb, heif_channel_Cr, heif_channel_Alpha};
    for (int k = 0; k < 4; ++k) {
        if ((k == 3 && !alpha_bits) || ((k == 1 || k == 2) && !sampling))
            continue;
        int w = width, h = height, b = k == 3 ? alpha_bits : bits;
        if (k == 1 || k == 2) {
            if (sampling == heif_chroma_420 || sampling == heif_chroma_422)
                w = (w + 1) / 2;
            if (sampling == heif_chroma_420)
                h = (h + 1) / 2;
        }
        OK(heif_image_add_plane(i, order[k], w, h, b));
        size_t stride = 0;
        uint8_t *p = heif_image_get_plane2(i, order[k], &stride);
        assert(p && stride >= (size_t)w * (1 + (b > 8)));
        for (int y = 0; y < h; ++y)
            for (int x = 0; x < w; ++x) {
                uint16_t v = (x * 7 + y * 11 + seed * 13 + k * 73) & ((1 << b) - 1);
                if (b == 8)
                    p[y * stride + x] = v;
                else
                    memcpy(p + y * stride + 2 * x, &v, 2);
            }
    }
    return i;
}

static heif_item_id still(heif_context *c, heif_encoder *e, int side, int grid, int seed, int primary) {
    heif_image_handle *h = NULL;
    if (!grid) {
        heif_image *i = raster(side, side, heif_chroma_420, 8, 0, seed);
        OK(heif_context_encode_image(c, i, e, NULL, &h));
        heif_image_release(i);
    } else {
        heif_image *tiles[4];
        for (int j = 0; j < 4; ++j)
            tiles[j] = raster(side / 2, side / 2, heif_chroma_420, 8, 0, seed + j);
        OK(heif_context_encode_grid(c, tiles, 2, 2, e, NULL, &h));
        for (int j = 0; j < 4; ++j)
            heif_image_release(tiles[j]);
    }
    if (primary)
        OK(heif_context_set_primary_image(c, h));
    heif_item_id id = heif_image_handle_get_item_id(h);
    heif_image_handle_release(h);
    return id;
}

static heif_track *visual(heif_context *c) {
    heif_context_set_sequence_timescale(c, 1000);
    heif_track_options *opt = heif_track_options_alloc();
    heif_track_options_set_timescale(opt, 1000);
    heif_sequence_encoding_options *so = heif_sequence_encoding_options_alloc();
    so->gop_structure = heif_sequence_gop_structure_intra_only;
    heif_track *t = NULL;
    OK(heif_context_add_visual_sequence_track(c, 64, 64, heif_track_type_video, opt, so, &t));
    heif_sequence_encoding_options_release(so);
    heif_track_options_release(opt);
    return t;
}

static void frames(heif_encoder *e, heif_track *t) {
    heif_sequence_encoding_options *so = heif_sequence_encoding_options_alloc();
    so->gop_structure = heif_sequence_gop_structure_intra_only;
    for (int j = 0; j < 2; ++j) {
        heif_image *i = raster(64, 64, heif_chroma_420, 8, 0, j + 4);
        heif_image_set_duration(i, 47 + 24 * j);
        OK(heif_track_encode_sequence_image(t, i, e, so));
        heif_image_release(i);
    }
    OK(heif_track_encode_end_of_sequence(t, e));
    heif_sequence_encoding_options_release(so);
}
