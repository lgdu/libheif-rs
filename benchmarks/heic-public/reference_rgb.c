// SPDX-License-Identifier: LGPL-3.0-or-later
// Plain C counterpart of the check/time RGB8 modes in reference.cc.
// Use the same public calls. Keep the input, output and all loaded libraries
// alive through the pixels checkpoint. Never unload or trim the host.
#define _POSIX_C_SOURCE 200809L
#include <libheif/heif.h>
#include <libheif/heif_items.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

#define REQUIRE(expr) do { if (!(expr)) { fprintf(stderr, "failed: %s\n", #expr); exit(2); } } while (0)
#define CHECK(expr) REQUIRE((expr).code == heif_error_Ok)

#ifdef HEIF_MEMORY_CHECKPOINTS
static void checkpoint(char mark) {
    char reply;
    REQUIRE(write(STDERR_FILENO, &mark, 1) == 1 && read(STDIN_FILENO, &reply, 1) == 1 && reply == mark);
}
#else
#define checkpoint(mark) ((void)0)
#endif
#ifdef HEIF_AVIF_METER
void avif_meter_begin(void);
void avif_meter_finish(void);
#elif defined(HEIF_HEIC_METER)
void heic_meter_begin(void);
void heic_meter_finish(void);
#endif

static int available(enum heif_compression_format fmt, const char *name) {
    const heif_decoder_descriptor *list[16];
    int n = heif_get_decoder_descriptors(fmt, list, 16);
    for (int i = 0; i < n; ++i) {
        const char *id = heif_decoder_descriptor_get_id_name(list[i]);
        if (id && !strcmp(id, name)) return 1;
    }
    return 0;
}

static uint64_t now(void) {
    struct timespec ts;
    REQUIRE(clock_gettime(CLOCK_MONOTONIC, &ts) == 0);
    return ts.tv_sec * UINT64_C(1000000000) + ts.tv_nsec;
}

int main(int argc, char **argv) {
    checkpoint('E');
    REQUIRE(argc == 4 && (!strcmp(argv[2], "1") || !strcmp(argv[2], "2") || !strcmp(argv[2], "4")));
    REQUIRE(!strcmp(heif_get_version(), "1.23.7") && heif_get_version_number() == LIBHEIF_NUMERIC_VERSION);
    CHECK(heif_init(NULL));
    checkpoint('L');
    signal(SIGPIPE, SIG_IGN);
    const int threads = argv[2][0] - '0';
    const int avif = !strcmp(argv[3], "time-avif-rgb8") || !strcmp(argv[3], "check-avif-rgb8");
    const int timed = !strcmp(argv[3], "time-avif-rgb8") || !strcmp(argv[3], "time-rgb8");
    REQUIRE(avif || timed || !strcmp(argv[3], "check-rgb8"));
    struct stat st;
    FILE *file = fopen(argv[1], "rb");
    REQUIRE(file && fstat(fileno(file), &st) == 0 && S_ISREG(st.st_mode));
    REQUIRE(st.st_size > 0 && (uintmax_t)st.st_size <= SIZE_MAX);
    const size_t size = (size_t)st.st_size;
    unsigned char *input = malloc(size);
    REQUIRE(input && fread(input, 1, size, file) == size && fclose(file) == 0);
    checkpoint('I');
    const uint64_t start = now();
#ifdef HEIF_AVIF_METER
    avif_meter_begin();
#elif defined(HEIF_HEIC_METER)
    heic_meter_begin();
#endif
    heif_context *ctx = heif_context_alloc();
    REQUIRE(ctx);
    heif_context_set_max_decoding_threads(ctx, threads == 1 ? 0 : threads);
    CHECK(heif_context_read_from_memory_without_copy(ctx, input, size, NULL));
    checkpoint('R');
    heif_image_handle *handle = NULL;
    CHECK(heif_context_get_primary_image_handle(ctx, &handle));
    REQUIRE(handle);
    const heif_item_id id = heif_image_handle_get_item_id(handle);
    const uint32_t type = heif_item_get_item_type(ctx, id);
    const int grid = type == heif_item_type_grid;
    int av1 = type == heif_item_type_av01;
    if (grid && avif) {
        heif_item_id tile = 0;
        CHECK(heif_image_handle_get_grid_image_tile_id(handle, 0, 0, 0, &tile));
        av1 = heif_item_get_item_type(ctx, tile) == heif_item_type_av01;
    }
    REQUIRE(av1 == avif);
    const char *decoder = av1 ? "dav1d" : "libde265";
    if (!timed) REQUIRE(available(av1 ? heif_compression_AV1 : heif_compression_HEVC, decoder));
    const int w = heif_image_handle_get_width(handle), h = heif_image_handle_get_height(handle);
    heif_decoding_options *opt = heif_decoding_options_alloc();
    REQUIRE(opt);
    opt->decoder_id = decoder;
    opt->strict_decoding = 1;
    opt->num_codec_threads = grid ? 1 : threads;
    heif_image *img = NULL;
    checkpoint('H');
    CHECK(heif_decode_image(handle, &img, heif_colorspace_RGB, heif_chroma_interleaved_RGB, opt));
    REQUIRE(img);
    const enum heif_channel ch = heif_channel_interleaved;
    size_t stride = 0;
    const uint8_t *pixels = heif_image_get_plane_readonly2(img, ch, &stride);
#ifdef HEIF_AVIF_METER
    avif_meter_finish();
#elif defined(HEIF_HEIC_METER)
    heic_meter_finish();
#endif
    const uint64_t elapsed = now() - start;
    checkpoint('P');
    REQUIRE(pixels && w > 0 && h > 0 && (size_t)w <= SIZE_MAX / 3);
    const size_t row = (size_t)w * 3;
    REQUIRE(stride >= row && (size_t)h <= SIZE_MAX / stride);
    REQUIRE(heif_image_get_chroma_format(img) == heif_chroma_interleaved_RGB);
    REQUIRE(heif_image_get_width(img, ch) == w && heif_image_get_height(img, ch) == h);
    REQUIRE(heif_image_get_bits_per_pixel_range(img, ch) == 8);
    if (timed) {
        REQUIRE(printf("%d %d %zu %llu\n", w, h, row * h, (unsigned long long)elapsed) > 0);
    } else {
        REQUIRE(printf("%d %d 8\n", w, h) > 0);
        for (int y = 0; y < h; ++y) REQUIRE(fwrite(pixels + y * stride, 1, row, stdout) == row);
    }
    heif_image_release(img);
    heif_decoding_options_free(opt);
    heif_image_handle_release(handle);
    heif_context_free(ctx);
    free(input);
    REQUIRE(fflush(stdout) == 0);
    heif_deinit();
    return 0;
}
