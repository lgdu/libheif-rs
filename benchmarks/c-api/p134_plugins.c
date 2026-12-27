// SPDX-License-Identifier: LGPL-3.0-or-later
// Exercise upstream AOM modules as distinct from the integrated codecs.
// The optional upstream build has no built-in AOM decoder. Its encoder
// does have the same ID, so select the added descriptor by identity.
#include "author.h"
#include <libheif/heif_plugin.h>
#include <openssl/evp.h>
#ifdef __cplusplus
#include <libheif/heif_cxx.h>
#endif

enum { W = 66, H = 50 };
typedef struct {
    const char *name;
    heif_chroma input;
    int depth;
    const char *sampling;
    int alpha;
} Sample;

static const Sample cases[] = {
    {"rgb", heif_chroma_interleaved_RGB, 8, "420", 0},
    {"rgb444", heif_chroma_interleaved_RGB, 8, "444", 0},
    {"rgba", heif_chroma_interleaved_RGBA, 8, "420", 1},
    {"discard-alpha", heif_chroma_interleaved_RGBA, 8, "420", 0},
    {"yuv422", heif_chroma_444, 8, "422", 0},
    {"yuv10", heif_chroma_444, 10, "420", 0},
    {"rgb10", heif_chroma_interleaved_RRGGBB_BE, 10, "444", 0},
    {"gray", heif_chroma_planar, 8, "420", 0}
};

static void write_sample(const heif_encoder_descriptor *desc, const Sample *s, const char *file) {
    heif_context *ctx = heif_context_alloc();
    heif_encoder *e = NULL;
    OK(heif_context_get_encoder(ctx, desc, &e));
    assert(heif_encoder_has_default(e, "quality"));
    int bounded = 0, low = 0, high = 0;
    OK(heif_encoder_parameter_integer_valid_range(e, "quality", &bounded, &low, &high));
    assert(bounded && low == 0 && high == 100);
    const char *const *choices = NULL;
    OK(heif_encoder_parameter_string_valid_values(e, "chroma", &choices));
    int found = 0;
    for (int i = 0; choices && choices[i]; ++i) found |= !strcmp(choices[i], s->sampling);
    assert(found);
    OK(heif_encoder_set_parameter_integer(e, "threads", 1));
    OK(heif_encoder_set_parameter(e, "quality", "80"));
    OK(heif_encoder_set_parameter_boolean(e, "lossless-alpha", 1));
    OK(heif_encoder_set_parameter_string(e, "chroma", s->sampling));
    heif_error bad = heif_encoder_set_parameter_string(e, "chroma", "invalid");
    assert(bad.code == heif_error_Usage_error && bad.subcode == heif_suberror_Invalid_parameter_value);
    int value = 0;
    OK(heif_encoder_get_parameter_integer(e, "threads", &value));
    assert(value == 1);
    OK(heif_encoder_get_parameter_boolean(e, "lossless-alpha", &value));
    assert(value == 1);
    char text[32] = {0};
    OK(heif_encoder_get_parameter(e, "chroma", text, sizeof text));
    assert(!strcmp(text, s->sampling));
    OK(heif_encoder_get_parameter_string(e, "chroma", text, sizeof text));
    assert(!strcmp(text, s->sampling));
    heif_image *image = NULL;
    const int rgb = s->input >= heif_chroma_interleaved_RGB;
    const heif_colorspace space = rgb ? heif_colorspace_RGB :
        s->input == heif_chroma_planar ? heif_colorspace_monochrome : heif_colorspace_YCbCr;
    OK(heif_image_create(W, H, space, s->input, &image));
    for (int p = 0; p < (space == heif_colorspace_YCbCr ? 3 : 1); ++p) {
        heif_channel channel = rgb ? heif_channel_interleaved : (heif_channel)p;
        OK(heif_image_add_plane(image, channel, W, H, s->depth));
        size_t stride = 0;
        uint8_t *data = heif_image_get_plane2(image, channel, &stride);
        assert(data);
        const int components = rgb ? (s->input == heif_chroma_interleaved_RGBA ? 4 : 3) : 1;
        if (s->depth == 8) {
            fill(data, stride, W, H, components);
        } else {
            assert(stride >= 2u * W * components);
            for (int y = 0; y < H; ++y) for (int x = 0; x < W * components; ++x) {
                uint16_t word = (x * 31 + y * 19 + p * 101) & 1023;
                uint8_t *dst = data + y * stride + x * 2;
                if (rgb) {
                    dst[0] = word >> 8;
                    dst[1] = (uint8_t)word;
                } else {
                    memcpy(dst, &word, sizeof word);
                }
            }
        }
    }
    heif_encoding_options *opt = heif_encoding_options_alloc();
    opt->save_alpha_channel = s->alpha;
    heif_image_handle *handle = NULL;
    OK(heif_context_encode_image(ctx, image, e, opt, &handle));
    OK(heif_context_write_to_file(ctx, file));
    heif_image_handle_release(handle);
    heif_encoding_options_free(opt);
    heif_image_release(image);
    heif_encoder_release(e);
    heif_context_free(ctx);
}

static void digest(heif_image *image) {
#ifdef __cplusplus
    const heif::Image owned(image);
#endif
    EVP_MD_CTX *ctx = EVP_MD_CTX_new();
    assert(ctx && EVP_DigestInit_ex(ctx, EVP_sha256(), NULL));
    for (int c = 0; c <= heif_channel_interleaved; ++c) {
        if (c > heif_channel_Alpha && c < heif_channel_interleaved) continue;
        const heif_channel channel = (heif_channel)c;
        size_t stride = 0;
#ifdef __cplusplus
        if (!owned.has_channel(channel)) continue;
        const uint8_t *pixels = owned.get_plane2(channel, &stride);
        int w = owned.get_width(channel), h = owned.get_height(channel);
        int bits = owned.get_bits_per_pixel(channel);
        int range = owned.get_bits_per_pixel_range(channel);
#else
        if (!heif_image_has_channel(image, channel)) continue;
        const uint8_t *pixels = heif_image_get_plane_readonly2(image, channel, &stride);
        int w = heif_image_get_width(image, channel), h = heif_image_get_height(image, channel);
        int bits = heif_image_get_bits_per_pixel(image, channel);
        int range = heif_image_get_bits_per_pixel_range(image, channel);
#endif
        // Hash visible rows and layout, never allocator-specific padding.
        const size_t bytes = w * (size_t)((bits + 7) / 8);
        assert(pixels && w > 0 && h > 0 && bits > 0 && range > 0 && stride >= bytes);
        const int metadata[] = {c, w, h, bits, range};
        assert(EVP_DigestUpdate(ctx, metadata, sizeof metadata));
        for (int y = 0; y < h; y++) assert(EVP_DigestUpdate(ctx, pixels + y * stride, bytes));
    }
    unsigned char hash[32];
    assert(EVP_DigestFinal_ex(ctx, hash, NULL));
    EVP_MD_CTX_free(ctx);
    for (size_t i = 0; i < sizeof hash; ++i) printf("%02x", hash[i]);
    puts("");
#ifndef __cplusplus
    heif_image_release(image);
#endif
}

static void read_sample(const Sample *s, const char *file) {
#ifdef __cplusplus
    heif::Context ctx;
    ctx.read_from_file(file);
    auto caller = ctx.get_primary_image_handle();
    heif_image_handle *handle = caller.get_raw_image_handle();
#else
    heif_context *ctx = heif_context_alloc();
    OK(heif_context_read_from_file(ctx, file, NULL));
    heif_image_handle *handle = NULL;
    OK(heif_context_get_primary_image_handle(ctx, &handle));
#endif
    assert(heif_image_handle_has_alpha_channel(handle) == s->alpha);
    heif_decoding_options *opt = heif_decoding_options_alloc();
    opt->decoder_id = "aom";
    for (int mode = 0; mode < 5; ++mode) {
        if (mode == 4 && s->depth == 8) continue;
        heif_colorspace space = heif_colorspace_undefined;
        heif_chroma chroma = heif_chroma_undefined;
        if (mode > 0 && mode < 4) {
            space = heif_colorspace_RGB;
            chroma = mode == 1 ? heif_chroma_interleaved_RGB :
                     mode == 2 ? heif_chroma_interleaved_RGBA :
                     heif_chroma_interleaved_RRGGBBAA_LE;
        }
        opt->convert_hdr_to_8bit = mode == 4;
        heif_image *image = NULL;
        OK(heif_decode_image(handle, &image, space, chroma, opt));
        assert(image);
        printf("%s,%d,%d,%d,", s->name, mode, heif_image_get_colorspace(image),
               heif_image_get_chroma_format(image));
        digest(image);
    }
    heif_decoding_options_free(opt);
#ifndef __cplusplus
    heif_image_handle_release(handle);
    heif_context_free(ctx);
#endif
}

int main(int argc, char **argv) {
    assert(argc == 5);
    init(argv[1]);
    int write = !strcmp(argv[2], "write");
    void *anchor = dlopen(argv[3], RTLD_NOW);
    assert(anchor);
    const heif_encoder_descriptor *before[32], *after[32], *added = NULL;
    int n = heif_get_encoder_descriptors(heif_compression_AV1, NULL, before, 32);
    const heif_plugin_info *plugin = NULL;
    OK(heif_load_plugin(argv[3], &plugin));
    assert(plugin);
    if (write) {
        assert(heif_get_encoder_descriptors(heif_compression_AV1, NULL, after, 32) == n + 1);
        for (int i = 0; i <= n; i++) {
            int seen = 0;
            for (int j = 0; j < n; j++) if (before[j] == after[i]) seen = 1;
            if (!seen) added = after[i];
        }
        assert(added && !strcmp(heif_encoder_descriptor_get_id_name(added), "aom"));
    } else {
        assert(plugin->type == heif_plugin_type_decoder);
    }
    for (size_t i = 0; i < sizeof cases / sizeof cases[0]; ++i) {
        char file[4096];
        assert(snprintf(file, sizeof file, "%s/%s.avif", argv[4], cases[i].name) < (int)sizeof file);
        if (write) write_sample(added, &cases[i], file);
        else read_sample(&cases[i], file);
    }
    OK(heif_unload_plugin(plugin));
    heif_deinit();
    dlclose(anchor);
}
