// SPDX-License-Identifier: LGPL-3.0-or-later
// Check that settings affect real encoder passes.
// Re-open the serialized bytes and compare native YUV and alpha separately.
#define _GNU_SOURCE
#include <assert.h>
#include <dlfcn.h>
#include <inttypes.h>
#include <libheif/heif.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>

enum { W = 128, H = 96 };
struct bytes { uint8_t *data; size_t size; };
struct pixels { uint64_t yuv, alpha; };
static const heif_channel channels[] = {
    heif_channel_Y, heif_channel_Cb, heif_channel_Cr, heif_channel_Alpha
};

static void check(heif_error error) {
    if (!error.code) return;
    fprintf(stderr, "%d/%d %s\n", error.code, error.subcode, error.message);
    exit(2);
}

static heif_error store(heif_context *ctx, const void *data, size_t size, void *user) {
    (void)ctx;
    struct bytes *file = user;
    assert(size && data && size <= SIZE_MAX - file->size);
    file->data = realloc(file->data, file->size + size);
    assert(file->data);
    memcpy(file->data + file->size, data, size);
    file->size += size;
    return heif_error_success;
}

static heif_image *source(int alpha) {
    heif_image *im = NULL;
    check(heif_image_create(W, H, heif_colorspace_YCbCr, heif_chroma_420, &im));
    for (int p = 0; p < 3 + alpha; ++p) {
        int step = (p == 1 || p == 2) ? 2 : 1;
        check(heif_image_add_plane(im, channels[p], W/step, H/step, 8));
        size_t stride = 0;
        uint8_t *data = heif_image_get_plane2(im, channels[p], &stride);
        assert(data && stride >= (size_t)W/step);
        for (int y = 0; y < H/step; ++y)
            for (int x = 0; x < W/step; ++x)
                data[y*stride+x] = (uint8_t)(x*(3+p) + y*(5+p) + x*y%29 + (x/16 ^ y/16)*61);
    }
    return im;
}

static struct pixels digest(const heif_image *im, int alpha) {
    struct pixels hash = {UINT64_C(14695981039346656037), UINT64_C(14695981039346656037)};
    for (int p = 0; p < 3 + alpha; ++p) {
        int step = (p == 1 || p == 2) ? 2 : 1;
        size_t stride = 0;
        const uint8_t *data = heif_image_get_plane_readonly2(im, channels[p], &stride);
        assert(data && stride >= (size_t)W/step && heif_image_get_bits_per_pixel_range(im, channels[p]) == 8);
        assert(heif_image_get_width(im, channels[p]) == W/step && heif_image_get_height(im, channels[p]) == H/step);
        uint64_t *h = p == 3 ? &hash.alpha : &hash.yuv;
        for (int y = 0; y < H/step; ++y)
            for (int x = 0; x < W/step; ++x)
                *h = (*h ^ data[y*stride+x]) * UINT64_C(1099511628211);
    }
    return hash;
}

static struct pixels ordered(heif_image *input, int av1, const char *first, const char *first_value,
                             const char *name, const char *value) {
    heif_context *ctx = heif_context_alloc();
    heif_encoder *encoder = NULL;
    check(heif_context_get_encoder_for_format(ctx, av1 ? heif_compression_AV1 : heif_compression_HEVC, &encoder));
    check(heif_encoder_set_lossy_quality(encoder, 63));
    if (av1) check(heif_encoder_set_parameter_integer(encoder, "threads", 1));
    else {
        check(heif_encoder_set_parameter(encoder, "x265:frame-threads", "1"));
        check(heif_encoder_set_parameter(encoder, "x265:pools", "none"));
    }
    if (first) check(heif_encoder_set_parameter(encoder, first, first_value));
    if (name) check(heif_encoder_set_parameter(encoder, name, value));
    check(heif_context_encode_image(ctx, input, encoder, NULL, NULL));
    heif_encoder_release(encoder);
    heif_writer writer = {1, store};
    struct bytes file = {0};
    check(heif_context_write(ctx, &writer, &file));
    heif_context_free(ctx);

    ctx = heif_context_alloc();
    check(heif_context_read_from_memory_without_copy(ctx, file.data, file.size, NULL));
    heif_image_handle *handle = NULL;
    check(heif_context_get_primary_image_handle(ctx, &handle));
    assert(!!heif_image_handle_has_alpha_channel(handle) == av1);
    heif_image *decoded = NULL;
    check(heif_decode_image(handle, &decoded, heif_colorspace_YCbCr, heif_chroma_420, NULL));
    struct pixels hash = digest(decoded, av1);
    printf("%s,", av1 ? "aom" : "x265");
    if (first) printf("%s=%s+", first, first_value);
    printf("%s,%s,%016" PRIx64 ",%016" PRIx64 "\n",
           name ? name : "quality", value, hash.yuv, av1 ? hash.alpha : 0);
    heif_image_release(decoded);
    heif_image_handle_release(handle);
    heif_context_free(ctx);
    free(file.data);
    return hash;
}

static struct pixels roundtrip(heif_image *input, int av1, const char *name, const char *value) {
    return ordered(input, av1, NULL, NULL, name, value);
}

// Plugin-specific options pass through the public setter. The plugin
// validates their names and values when the encoding operation starts.
static void reject(heif_image *input, int av1, const char *name, const char *value,
                   heif_error_code code, heif_suberror_code subcode) {
    heif_context *ctx = heif_context_alloc();
    heif_encoder *encoder = NULL;
    check(heif_context_get_encoder_for_format(ctx, av1 ? heif_compression_AV1 : heif_compression_HEVC, &encoder));
    if (av1) check(heif_encoder_set_parameter_integer(encoder, "threads", 1));
    if (!strcmp(name, "tune")) check(heif_encoder_set_lossless(encoder, 1));
    heif_error err = heif_encoder_set_parameter(encoder, name, value);
    // Older libaom builds can reject "iq" at set time.
    int at_set = err.code != heif_error_Ok;
    if (at_set) assert(!strcmp(name, "tune"));
    else err = heif_context_encode_image(ctx, input, encoder, NULL, NULL);
    printf("reject,%s,%s,%s,%d/%d\n", name, value, at_set ? "set" : "encode", err.code, err.subcode);
    assert(err.code == code && err.subcode == subcode);
    heif_encoder_release(encoder);
    heif_context_free(ctx);
}

int main(int argc, char **argv) {
    Dl_info info;
    struct stat want, got;
    assert(argc == 2 && dladdr((void *)heif_context_encode_image, &info));
    assert(!stat(argv[1], &want) && !stat(info.dli_fname, &got));
    assert(want.st_dev == got.st_dev && want.st_ino == got.st_ino);
    check(heif_init(NULL));
    heif_image *yuv = source(0);
    struct pixels base = roundtrip(yuv, 0, NULL, "63");
    assert(roundtrip(yuv, 0, "preset", "ultrafast").yuv != base.yuv);
    assert(roundtrip(yuv, 0, "tune", "grain").yuv != base.yuv);
    assert(roundtrip(yuv, 0, "tu-intra-depth", "1").yuv != base.yuv);
    struct pixels complex = roundtrip(yuv, 0, "complexity", "95");
    struct pixels crf = roundtrip(yuv, 0, "x265:crf", "35");
    struct pixels rd = roundtrip(yuv, 0, "x265:rd", "2");
    assert(complex.yuv != base.yuv && crf.yuv != base.yuv && rd.yuv != base.yuv);
    assert(ordered(yuv, 0, "x265:crf", "35", "quality", "63").yuv == base.yuv);
    assert(ordered(yuv, 0, "quality", "42", "x265:crf", "35").yuv == crf.yuv);
    assert(ordered(yuv, 0, "x265:rd", "2", "complexity", "95").yuv == complex.yuv);
    assert(ordered(yuv, 0, "x265:rd", "2", "complexity", "30").yuv == rd.yuv);
    assert(ordered(yuv, 0, "complexity", "95", "x265:rd", "2").yuv != complex.yuv);
    assert(roundtrip(yuv, 0, "quality", "42").yuv != base.yuv);
    assert(roundtrip(yuv, 0, "lossless", "1").yuv == digest(yuv, 0).yuv);
    reject(yuv, 0, "x265:unknown-xyz", "1", heif_error_Usage_error, heif_suberror_Unsupported_parameter);
    reject(yuv, 0, "x265:rd", "99", heif_error_Encoding_error, heif_suberror_Encoder_initialization);
    reject(yuv, 1, "aom:unknown-xyz", "1", heif_error_Encoder_plugin_error, heif_suberror_Unsupported_parameter);
    reject(yuv, 1, "aom:cpu-used", "99", heif_error_Encoder_plugin_error, heif_suberror_Unsupported_parameter);
    reject(yuv, 1, "tune", "iq", heif_error_Usage_error, heif_suberror_Invalid_parameter_value);
    heif_image_release(yuv);

    heif_image *yuva = source(1);
    base = roundtrip(yuva, 1, NULL, "63");
    struct pixels fast = roundtrip(yuva, 1, "speed", "8");
    assert(fast.yuv != base.yuv && fast.alpha != base.alpha);
    assert(roundtrip(yuva, 1, "tune", "psnr").yuv != base.yuv);
    assert(roundtrip(yuva, 1, "realtime", "true").yuv != base.yuv);
    assert(roundtrip(yuva, 1, "min-q", "50").yuv != base.yuv);
    assert(roundtrip(yuva, 1, "max-q", "8").yuv != base.yuv);
    assert(roundtrip(yuva, 1, "quality", "42").yuv != base.yuv);
    assert(roundtrip(yuva, 1, "aom:cq-level", "40").yuv != base.yuv);
    // Private options are not copied into the fresh alpha encoder.
    struct pixels separate = roundtrip(yuva, 1, "aom:cpu-used", "8");
    assert(separate.yuv == fast.yuv && separate.alpha == base.alpha);
    separate = roundtrip(yuva, 1, "alpha-quality", "90");
    assert(separate.yuv == base.yuv && separate.alpha != base.alpha);
    separate = roundtrip(yuva, 1, "alpha-min-q", "50");
    assert(separate.yuv == base.yuv && separate.alpha != base.alpha);
    separate = roundtrip(yuva, 1, "alpha-max-q", "8");
    assert(separate.yuv == base.yuv && separate.alpha != base.alpha);
    separate = roundtrip(yuva, 1, "lossless-alpha", "true");
    assert(separate.yuv == base.yuv && separate.alpha == digest(yuva, 1).alpha);
    separate = roundtrip(yuva, 1, "lossless", "1");
    assert(separate.yuv == digest(yuva, 1).yuv && separate.alpha == digest(yuva, 1).alpha);
    // A single small tile need not change pixels under these two settings.
    roundtrip(yuva, 1, "auto-tiles", "true");
    roundtrip(yuva, 1, "enable-intrabc", "false");
    heif_image_release(yuva);
    heif_deinit();
    return 0;
}
