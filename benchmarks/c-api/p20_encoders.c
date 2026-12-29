// SPDX-License-Identifier: LGPL-3.0-or-later
// Invoke the installed API from a fresh process for each loader scenario.
#define _GNU_SOURCE
#include <assert.h>
#include <dlfcn.h>
#include <libheif/heif.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <x265.h>

#define STRINGIFY(x) #x
#define STR(x) STRINGIFY(x)

static int loaded(const char *name) {
    void *handle = dlopen(name, RTLD_NOLOAD | RTLD_NOW);
    if (!handle) return 0;
    dlclose(handle);
    return 1;
}

static void check(heif_error err) {
    if (err.code) {
        fprintf(stderr, "%d/%d %s\n", err.code, err.subcode, err.message ? err.message : "");
        exit(1);
    }
}

static pthread_barrier_t start;
static enum heif_compression_format format;

static void *query(void *available) {
    int rc = pthread_barrier_wait(&start);
    assert(rc == 0 || rc == PTHREAD_BARRIER_SERIAL_THREAD);
    assert(heif_have_encoder_for_format(format) == *(const int *)available);
    return NULL;
}

static void encode(heif_context *ctx, heif_encoder *encoder, const char *path) {
    heif_image *image = NULL;
    check(heif_image_create(64, 64, heif_colorspace_RGB, heif_chroma_interleaved_RGB, &image));
    check(heif_image_add_plane(image, heif_channel_interleaved, 64, 64, 8));
    size_t stride = 0;
    uint8_t *rgb = heif_image_get_plane2(image, heif_channel_interleaved, &stride);
    assert(rgb && stride >= 192);
    for (size_t y = 0; y < 64; ++y) memset(rgb + stride * y, 3 * y, 192);
    check(heif_context_encode_image(ctx, image, encoder, NULL, NULL));
    check(heif_context_write_to_file(ctx, path));
    heif_image_release(image);
}

static void decode(const char *path) {
    heif_context *ctx = heif_context_alloc();
    assert(ctx);
    check(heif_context_read_from_file(ctx, path, NULL));
    heif_image_handle *handle = NULL;
    check(heif_context_get_primary_image_handle(ctx, &handle));
    heif_image *image = NULL;
    check(heif_decode_image(handle, &image, heif_colorspace_RGB, heif_chroma_interleaved_RGB, NULL));
    size_t stride = 0;
    const uint8_t *rgb = heif_image_get_plane_readonly2(image, heif_channel_interleaved, &stride);
    assert(rgb && stride >= 192 && heif_image_get_primary_height(image) == 64);
    assert(rgb[0] < 16 && rgb[63 * stride] > 160);
    heif_image_release(image);
    heif_image_handle_release(handle);
    heif_context_free(ctx);
}

int main(int argc, char **argv) {
    assert(argc == 5 || argc == 6);
    const int hevc = !strcmp(argv[2], "x265");
    assert(hevc || !strcmp(argv[2], "aom"));
    const char *x265 = "libx265.so." STR(X265_BUILD);
    const char *encoder_lib = hevc ? x265 : argv[4];
    const char *other_lib = hevc ? argv[4] : x265;
    format = hevc ? heif_compression_HEVC : heif_compression_AV1;
    const enum heif_compression_format other = hevc ? heif_compression_AV1 : heif_compression_HEVC;
    int direct = !strcmp(argv[1], "static");
    int available = strcmp(argv[1], "missing") != 0;
    assert(direct || !available || !strcmp(argv[1], "shared"));
    assert(loaded(encoder_lib) == direct && loaded(other_lib) == direct);
    check(heif_init(NULL));
    assert(heif_have_decoder_for_format(format));
    assert(heif_have_decoder_for_format(other));
    if (!available) decode(argv[3]);
    assert(loaded(encoder_lib) == direct && loaded(other_lib) == direct);

    pthread_t threads[4];
    assert(!pthread_barrier_init(&start, NULL, 4));
    for (int i = 0; i < 4; ++i) assert(!pthread_create(&threads[i], NULL, query, &available));
    for (int i = 0; i < 4; ++i) assert(!pthread_join(threads[i], NULL));
    assert(!pthread_barrier_destroy(&start));
    assert(loaded(encoder_lib) == available && loaded(other_lib) == direct);
    assert(heif_get_encoder_descriptors(heif_compression_undefined, argv[2], NULL, 0) == available);
    assert(heif_get_encoder_descriptors(format, argv[2], NULL, 0) == available);
    heif_context *ctx = heif_context_alloc();
    assert(ctx);
    heif_encoder *encoder = NULL;
    heif_error err = heif_context_get_encoder_for_format(ctx, format, &encoder);
    if (available) {
        check(err);
        assert(encoder && strstr(heif_encoder_get_name(encoder), hevc ? "x265" : "AV1"));
        if (!hevc) {
            check(heif_encoder_set_parameter_integer(encoder, "threads", 2));
            if (argc == 6) {
                assert(!strcmp(argv[5], "lossless"));
                check(heif_encoder_set_lossless(encoder, 1));
            }
        }
        encode(ctx, encoder, argv[3]);
        heif_encoder_release(encoder);
    } else {
        assert(err.code != heif_error_Ok && !encoder);
    }
    heif_context_free(ctx);
    decode(argv[3]);
    assert(loaded(encoder_lib) == available && loaded(other_lib) == direct);
    assert(heif_have_encoder_for_format(other) && loaded(other_lib));
    heif_deinit();
    return 0;
}
