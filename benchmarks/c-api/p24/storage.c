// SPDX-License-Identifier: LGPL-3.0-or-later
// Interleave the two storage-only built-ins. The dedicated lossless setter
// must accept both values even though these formats have no lossy switch.
#include "../author.h"

static heif_image *source_image(int chroma, int depth) {
    heif_image *im = NULL;
    OK(heif_image_create(32, 24, chroma ? heif_colorspace_YCbCr : heif_colorspace_monochrome,
                         (heif_chroma)chroma, &im));
    for (int c = 0; c < (chroma ? 3 : 1); ++c) {
        const int w = c && chroma != 3 ? 16 : 32;
        const int h = c && chroma == 1 ? 12 : 24;
        OK(heif_image_add_plane(im, (heif_channel)c, w, h, depth));
        size_t stride = 0;
        uint8_t *plane = heif_image_get_plane2(im, (heif_channel)c, &stride);
        const size_t unit = depth > 8 ? 2 : 1;
        assert(plane && stride >= unit * w);
        for (int y = 0; y < h; ++y)
            for (int x = 0; x < w; ++x) {
                uint16_t v = (uint16_t)((x * 893 + y * 203 + c * 251 + 9) & ((1 << depth) - 1));
                memcpy(plane + y * stride + x * unit, &v, unit);
            }
    }
    return im;
}

static heif_encoder *encoder(heif_context *ctx, heif_compression_format fmt) {
    const heif_encoder_descriptor *d = NULL;
    assert(heif_get_encoder_descriptors(fmt, NULL, &d, 1) == 1);
    assert(heif_encoder_descriptor_supports_lossless_compression(d));
    heif_encoder *e = NULL;
    OK(heif_context_get_encoder(ctx, d, &e));
    return e;
}

static void encode(heif_encoder *e, const char *writer, const char *id, int chroma, int depth, int enabled) {
    heif_image *im = source_image(chroma, depth);
    heif_context *ctx = heif_context_alloc();
    assert(ctx);
    heif_error q = heif_encoder_set_lossy_quality(e, 71);
    heif_error l = heif_encoder_set_lossless(e, enabled);
    char name[96];
    snprintf(name, sizeof name, "store-%s-%s-%d-%d-%d.heif", writer, id, chroma, depth, enabled);
    heif_error save = heif_context_encode_image(ctx, im, e, NULL, NULL);
    if (!save.code)
        save = heif_context_write_to_file(ctx, name);
    printf("%s,%s,%d,%d,%d,%d/%d,%d/%d,%d/%d,%s\n", writer, id, chroma, depth, enabled,
           q.code, q.subcode, l.code, l.subcode, save.code, save.subcode, name);
    heif_context_free(ctx);
    heif_image_release(im);
}

int main(int argc, char **argv) {
    assert(argc == 3);
    init(argv[1]);
    heif_context *ctx = heif_context_alloc();
    heif_encoder *unc = encoder(ctx, heif_compression_uncompressed);
    heif_encoder *mask = encoder(ctx, heif_compression_mask);
    const int depths[] = {8, 10, 12, 16};
    for (int i = 0; i < 4; ++i)
        for (int c = 0; c < 4; ++c)
            for (int lossless = 1; lossless >= 0; --lossless) {
                encode(unc, argv[2], "unci", c, depths[i], lossless);
                if (!i && !c) encode(mask, argv[2], "mask", c, depths[i], lossless);
            }
    heif_encoder_release(mask);
    heif_encoder_release(unc);
    heif_context_free(ctx);
    heif_deinit();
}
