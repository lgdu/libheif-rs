// SPDX-License-Identifier: LGPL-3.0-or-later
// Compile once against 1.23.7 headers and run without recompiling for either ABI.
#define _GNU_SOURCE
#include <assert.h>
#include <dlfcn.h>
#include <libheif/heif.h>
#include <stdio.h>
#include <sys/stat.h>

static void record(const char *file, const char *field, unsigned limit,
                   heif_error e, int expected, int subcode) {
    if ((int)e.code != expected || (int)e.subcode != subcode) {
        fprintf(stderr, "%s %s=%u expected %d/%d, got %d/%d (%s)\n",
                file, field, limit, expected, subcode, e.code, e.subcode, e.message);
        assert(0);
    }
    printf("%s,%s,%u,%d,%d\n", file, field, limit, e.code, e.subcode);
}

// For each limit test one below the minimum, the exact minimum and zero.
// Use a fresh context so failed probes cannot hide retained charges.
#define CHECK_BOUNDARY(file, field, n, err, subcode) do { \
    const unsigned values[] = { (n)-1, (n), 0 }; \
    for (unsigned i = 0; i < 3; i++) { \
        heif_context *ctx = heif_context_alloc(); \
        assert(ctx); \
        heif_context_get_security_limits(ctx)->field = values[i]; \
        heif_error rc = heif_context_read_from_file(ctx, file, NULL); \
        record(file, #field, values[i], rc, i ? 0 : (err), i ? 0 : (subcode)); \
        heif_context_free(ctx); \
    } \
} while (0)
#define BOUNDARY(file, field, n, err) CHECK_BOUNDARY(file, field, n, err, 1000)

static void retained(const char *file, unsigned charge) {
    heif_context *ctx = heif_context_alloc();
    heif_security_limits *limits = heif_context_get_security_limits(ctx);
    assert(!heif_context_read_from_file(ctx, file, NULL).code);
    heif_image *image = NULL;
    assert(!heif_image_create(5, 3, heif_colorspace_monochrome, heif_chroma_monochrome, &image).code);
    // A failed plane allocation must not leak a charge on the retry.
    for (unsigned i = 0; i < 2; i++) {
        unsigned limit = charge + 64*64 + 15 - 1 + i;
        limits->max_total_memory = limit;
        heif_error rc = heif_image_add_plane_safe(image, heif_channel_Y, 5, 3, 8, limits);
        record(file, "retained_plus_plane", limit, rc, i ? 0 : 6, i ? 0 : 1000);
    }
    heif_image_release(image);
    heif_context_free(ctx);
}

int main(int argc, char **argv) {
    assert(argc == 2);
    Dl_info provider;
    struct stat expected, loaded;
    assert(dladdr((void*)heif_context_get_security_limits, &provider));
    assert(!stat(argv[1], &expected) && !stat(provider.dli_fname, &loaded));
    assert(expected.st_dev == loaded.st_dev && expected.st_ino == loaded.st_ino);
    assert(!heif_init(NULL).code);
    puts("input,limit,value,code,subcode");
    BOUNDARY("rgb.heif", max_components, 3, 2);
    BOUNDARY("rgb.heif", max_number_of_tiles, 8, 6);
    BOUNDARY("pixel.heif", max_iso23001_17_pixel_size_bytes, 5, 6);
    BOUNDARY("cpat.heif", max_bayer_pattern_pixels, 4, 2);
    BOUNDARY("splz.heif", max_bayer_pattern_pixels, 4, 2);
    BOUNDARY("sbpm.heif", max_bad_pixels, 3, 2);
    BOUNDARY("snuc.heif", max_memory_block_size, 32, 6);
    BOUNDARY("snuc.heif", max_total_memory, 32, 6);
    BOUNDARY("pair.heif", max_total_memory, 64, 6);
    BOUNDARY("pair.heif", max_memory_block_size, 32, 6);
    retained("pair.heif", 64);
    // 3 samples each on the visual and metadata tracks. Physical sample
    // ranges and the presentation timeline cost 3 * (16+48) per track.
    // Their serialized tables add 84 and 68 bytes of logical storage.
    BOUNDARY("movie.avif", max_sequence_frames, 3, 6);
    BOUNDARY("movie.avif", max_memory_block_size, 3*48, 6);
    BOUNDARY("movie.avif", max_total_memory, 536, 6);
    retained("movie.avif", 536);
    CHECK_BOUNDARY("stsc-first.avif", max_sequence_frames, 3, 2, 0);
    heif_deinit();
}
