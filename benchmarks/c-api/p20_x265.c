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

static int loaded(void) {
    void *handle = dlopen("libx265.so." STR(X265_BUILD), RTLD_NOLOAD | RTLD_NOW);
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

static void *query(void *available) {
    int rc = pthread_barrier_wait(&start);
    assert(rc == 0 || rc == PTHREAD_BARRIER_SERIAL_THREAD);
    assert(heif_have_encoder_for_format(heif_compression_HEVC) == *(const int *)available);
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
    assert(argc == 3);
    int direct = !strcmp(argv[1], "static");
    int available = strcmp(argv[1], "missing") != 0;
    assert(direct || !available || !strcmp(argv[1], "shared"));
    assert(loaded() == direct);
    check(heif_init(NULL));
    assert(heif_have_encoder_for_format(heif_compression_AV1));
    assert(heif_have_decoder_for_format(heif_compression_HEVC));
    assert(heif_get_encoder_descriptors(heif_compression_undefined, "aom", NULL, 0) == 1);
    if (!available) decode(argv[2]);
    assert(loaded() == direct);

    pthread_t threads[4];
    assert(!pthread_barrier_init(&start, NULL, 4));
    for (int i = 0; i < 4; ++i) assert(!pthread_create(&threads[i], NULL, query, &available));
    for (int i = 0; i < 4; ++i) assert(!pthread_join(threads[i], NULL));
    assert(!pthread_barrier_destroy(&start));
    assert(loaded() == available);
    assert(heif_get_encoder_descriptors(heif_compression_HEVC, "x265", NULL, 0) == available);
    heif_context *ctx = heif_context_alloc();
    assert(ctx);
    heif_encoder *encoder = NULL;
    heif_error err = heif_context_get_encoder_for_format(ctx, heif_compression_HEVC, &encoder);
    if (available) {
        check(err);
        assert(encoder && strstr(heif_encoder_get_name(encoder), "x265"));
        encode(ctx, encoder, argv[2]);
        heif_encoder_release(encoder);
    } else {
        assert(err.code != heif_error_Ok && !encoder);
        assert(heif_have_encoder_for_format(heif_compression_AV1));
    }
    heif_context_free(ctx);
    decode(argv[2]);
    heif_deinit();
    return 0;
}
