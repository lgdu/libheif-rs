// SPDX-License-Identifier: LGPL-3.0-or-later
// Test fixture only. Use plugins.sh's 64x64 AVIF. Compile once as a client,
// and with -DPLUGIN_API=5 or 6 as a standalone libaom decoder module.
#define _GNU_SOURCE
#include <assert.h>
#ifdef NDEBUG
#error The plugin fixture must be built with assertions enabled
#endif
#include <libheif/heif.h>
#include <libheif/heif_plugin.h>
#include <stdlib.h>
#include <string.h>
#define DECODER_ID "p139-external-av1"

#ifdef PLUGIN_API
#include <aom/aom_decoder.h>
#include <aom/aomdx.h>

typedef struct {
    aom_codec_ctx_t codec;
    uintptr_t tag;
    int pushed, flushed, pulls;
} Decoder;

// The client observes these counters through the pinned module handle.
unsigned sessions[2];
static const char *name(void) { return "P13.9 external AV1"; }
static int priority(heif_compression_format f) { return f == heif_compression_AV1 ? 1 : 0; }
static int supports(const heif_decoder_plugin_compressed_format_description *d) {
    return priority(d->format);
}
static heif_error create(void **out, const heif_decoder_plugin_options *o) {
    assert(o->format == heif_compression_AV1 && o->strict_decoding && o->num_threads == 2);
#if PLUGIN_API >= 6
    assert(o->limits && o->limits->max_image_size_pixels == 8192);
#endif
    Decoder *d = calloc(1, sizeof(*d));
    assert(d);
    aom_codec_dec_cfg_t cfg = {.threads = (unsigned)o->num_threads, .allow_lowbitdepth = 1};
    assert(aom_codec_dec_init(&d->codec, aom_codec_av1_dx(), &cfg, 0) == AOM_CODEC_OK);
    *out = d;
    ++sessions[0];
    return heif_error_success;
}
// 1.23.7 treats a null v1 factory as a dummy plugin even with new_decoder2.
static heif_error legacy(void **out) { (void)out; abort(); }
static void destroy(void *ptr) {
    Decoder *d = ptr;
    assert(d->pulls == 2);
    assert(aom_codec_destroy(&d->codec) == AOM_CODEC_OK);
    free(d);
    ++sessions[1];
}
static heif_error push(void *ptr, const void *bytes, size_t n, uintptr_t tag) {
    Decoder *d = ptr;
    assert(!d->pushed && bytes && n);
    assert(aom_codec_decode(&d->codec, bytes, n, NULL) == AOM_CODEC_OK);
    d->tag = tag;
    d->pushed = 1;
    return heif_error_success;
}
static heif_error flush(void *ptr) {
    Decoder *d = ptr;
    assert(d->pushed && !d->flushed);
    d->flushed = 1;
    return heif_error_success;
}
static heif_error next(void *ptr, heif_image **out, uintptr_t *tag, const heif_security_limits *limits) {
    Decoder *d = ptr;
    assert(d->flushed && limits && limits->max_image_size_pixels == 8192);
    *out = NULL;
    if (++d->pulls == 1) return heif_error_success; // exercise delayed output
    aom_codec_iter_t iter = NULL;
    aom_image_t *img = aom_codec_get_frame(&d->codec, &iter);
    assert(img && img->fmt == AOM_IMG_FMT_I420 && img->d_w == 64 && img->d_h == 64);
    assert(!heif_image_create(64, 64, heif_colorspace_YCbCr, heif_chroma_420, out).code);
    for (int c = 0; c < 3; ++c) {
        int n = c ? 32 : 64;
        assert(!heif_image_add_plane(*out, c, n, n, 8).code);
        size_t stride;
        uint8_t *p = heif_image_get_plane2(*out, c, &stride);
        assert(p && stride >= (size_t)n);
        for (int y = 0; y < n; ++y) memcpy(p + y * stride, img->planes[c] + y * img->stride[c], n);
    }
    if (tag) *tag = d->tag;
    return heif_error_success;
}
static heif_decoder_plugin decoder = {
    .plugin_api_version = PLUGIN_API, .get_plugin_name = name,
#ifndef DUMMY
    .new_decoder = legacy,
#endif
    .free_decoder = destroy,
    .does_support_format = priority, .id_name = DECODER_ID,
    .minimum_required_libheif_version = LIBHEIF_MAKE_VERSION(1, 21, 0),
    .does_support_format2 = supports, .new_decoder2 = create, .push_data2 = push,
    .flush_data = flush, .decode_next_image2 = next
};
heif_plugin_info plugin_info = {1, heif_plugin_type_decoder, &decoder, NULL};
#else
#include "author.h"
#include <openssl/evp.h>

static int registered(void) {
    const heif_decoder_descriptor *entries[64];
    int n = heif_get_decoder_descriptors(heif_compression_AV1, entries, 64);
    int count = 0;
    for (int i = 0; i < n; ++i) {
        const char *id = heif_decoder_descriptor_get_id_name(entries[i]);
        if (id && !strcmp(id, DECODER_ID)) ++count;
    }
    return count;
}

static void digest_image(const heif_image *img) {
    EVP_MD_CTX *hash = EVP_MD_CTX_new();
    assert(hash && EVP_DigestInit_ex(hash, EVP_sha256(), NULL));
    for (int c = 0; c < 3; ++c) {
        int n = c ? 32 : 64;
        size_t stride;
        const uint8_t *src = heif_image_get_plane_readonly2(img, c, &stride);
        assert(src && stride >= (size_t)n);
        assert(heif_image_get_width(img, c) == n && heif_image_get_height(img, c) == n);
        for (int y = 0; y < n; ++y) assert(EVP_DigestUpdate(hash, src + y * stride, n));
    }
    unsigned char digest[32];
    assert(EVP_DigestFinal_ex(hash, digest, NULL));
    EVP_MD_CTX_free(hash);
    for (int i = 0; i < 32; ++i) printf("%02x", digest[i]);
    puts("");
}

int main(int argc, char **argv) {
    assert(argc == 4 || (argc == 5 && !strcmp(argv[4], "dummy")));
    init(argv[1]);
    void *module = dlopen(argv[2], RTLD_NOW | RTLD_LOCAL);
    assert(module);
    const unsigned *counts = dlsym(module, "sessions");
    assert(counts);
    const heif_plugin_info *info = NULL;
    assert(registered() == 0);
    OK(heif_load_plugin(argv[2], &info));
    assert(info && info->type == heif_plugin_type_decoder && registered() == 1);
    heif_context *ctx = heif_context_alloc();
    heif_context_get_security_limits(ctx)->max_image_size_pixels = 8192;
    OK(heif_context_read_from_file(ctx, argv[3], NULL));
    heif_image_handle *h = NULL;
    OK(heif_context_get_primary_image_handle(ctx, &h));
    heif_decoding_options *opt = heif_decoding_options_alloc();
    opt->decoder_id = DECODER_ID;
    opt->strict_decoding = 1;
    opt->num_codec_threads = 2;
    heif_image *img = NULL;
    heif_error status = heif_decode_image(h, &img, heif_colorspace_undefined, heif_chroma_undefined, opt);
    if (argc == 5) {
        assert(status.code == heif_error_Plugin_loading_error &&
               status.subcode == heif_suberror_No_matching_decoder_installed);
        assert(!img && counts[0] == 0 && counts[1] == 0);
        printf("dummy,%d/%d\n", status.code, status.subcode);
    } else {
        OK(status);
        assert(counts[0] == 1 && counts[1] == 1);
        digest_image(img);
    }
    if (img) heif_image_release(img);
    heif_decoding_options_free(opt);
    heif_image_handle_release(h);
    heif_context_free(ctx);
    OK(heif_unload_plugin(info));
    heif_deinit();
    dlclose(module);
}
#endif
