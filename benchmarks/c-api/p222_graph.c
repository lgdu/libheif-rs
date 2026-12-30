// SPDX-License-Identifier: LGPL-3.0-or-later
// Shared auxiliary, depth and thumbnail item references through stock headers.
#include "author.h"
#include <libheif/heif_aux_images.h>
#include <inttypes.h>

static heif_item_id add(heif_context *ctx, heif_encoder *enc, int side, int mono, uint8_t value) {
    heif_image *im = NULL;
    heif_image_handle *h = NULL;
    heif_channel channel = mono ? heif_channel_Y : heif_channel_interleaved;
    OK(heif_image_create(side, side, mono ? heif_colorspace_monochrome : heif_colorspace_RGB,
                         mono ? heif_chroma_monochrome : heif_chroma_interleaved_RGB, &im));
    OK(heif_image_add_plane(im, channel, side, side, 8));
    size_t stride;
    uint8_t *p = heif_image_get_plane2(im, channel, &stride);
    for (int y = 0; y < side; ++y)
        memset(p + y * stride, value, (size_t)side * (mono ? 1 : 3));
    OK(heif_context_encode_image(ctx, im, enc, NULL, &h));
    heif_item_id id = heif_image_handle_get_item_id(h);
    heif_image_release(im);
    heif_image_handle_release(h);
    return id;
}

static void type(heif_context *ctx, heif_item_id child, const char *name) {
    uint8_t data[96] = {0};
    assert(strlen(name) < sizeof(data) - 4);
    memcpy(data + 4, name, strlen(name));
    heif_property_id id = 0;
    OK(heif_item_add_raw_property(ctx, child, TAG("auxC"), NULL, data, 5 + strlen(name), 1, &id));
    assert(id);
}

enum attachment { SINGLE, BATCH, SPLIT, APPEND };
static void attach(heif_context *ctx, enum attachment how) {
    heif_item_id ids[] = {1, 2};
    for (unsigned i = 3; i <= 5; ++i) {
        uint32_t kind = i == 3 ? TAG("thmb") : TAG("auxl");
        if (how == BATCH) {
            OK(heif_context_add_item_references(ctx, kind, i, ids, 2));
        } else {
            if (how != APPEND)
                OK(heif_context_add_item_reference(ctx, kind, i, 1));
            if (how != SINGLE)
                OK(heif_context_add_item_reference(ctx, kind, i, 2));
        }
    }
}

static void create(heif_context *ctx, int av1, const char *mode, const char *path) {
    heif_encoder *enc = NULL;
    OK(heif_context_get_encoder_for_format(ctx, av1 ? heif_compression_AV1 : heif_compression_HEVC,
                                           &enc));
    if (av1) {
        OK(heif_encoder_set_parameter(enc, "speed", "6"));
        OK(heif_encoder_set_parameter(enc, "threads", "1"));
    } else {
        OK(heif_encoder_set_parameter(enc, "preset", "fast"));
        OK(heif_encoder_set_parameter(enc, "x265:pools", "none"));
        OK(heif_encoder_set_parameter(enc, "x265:frame-threads", "1"));
    }
    for (unsigned i = 1; i <= 5; ++i)
        assert(add(ctx, enc, i <= 2 ? 128 : 64, i > 3, (uint8_t)(40 * i)) == i);
    type(ctx, 4, "urn:example:p22:aux");
    type(ctx, 5, av1 ? "urn:mpeg:mpegB:cicp:systems:auxiliary:depth" : "urn:mpeg:hevc:2015:auxid:2");
    assert(!strcmp(mode, "batch") || !strcmp(mode, "single") || !strcmp(mode, "split"));
    attach(ctx, !strcmp(mode, "batch") ? BATCH : !strcmp(mode, "single") ? SINGLE : SPLIT);
    OK(heif_context_write_to_file(ctx, path));
    heif_encoder_release(enc);
}

static uint64_t pixels(heif_image_handle *handle) {
    heif_image *im = NULL;
    OK(heif_decode_image(handle, &im, heif_colorspace_RGB, heif_chroma_interleaved_RGB, NULL));
    size_t stride;
    const uint8_t *p = heif_image_get_plane_readonly2(im, heif_channel_interleaved, &stride);
    int w = heif_image_get_primary_width(im), h = heif_image_get_primary_height(im);
    assert(p && w == h && (w == 64 || w == 128));
    uint64_t hash = 14695981039346656037ULL;
    for (int y = 0; y < h; y++)
        for (int x = 0; x < 3 * w; x++)
            hash = (hash ^ p[y * stride + x]) * 1099511628211ULL;
    heif_image_release(im);
    return hash;
}

static void verify(heif_context *ctx) {
    printf("%d", heif_context_get_number_of_top_level_images(ctx));
    for (unsigned child = 3; child <= 5; child++) {
        printf(",");
        for (int group = 0; group < 5; ++group) {
            uint32_t kind = 0;
            heif_item_id *ids = NULL;
            size_t n = heif_context_get_item_references(ctx, child, group, &kind, &ids);
            if (!n)
                break;
            assert(n <= 2 && kind == (child == 3 ? TAG("thmb") : TAG("auxl")));
            if (group)
                printf("+");
            for (size_t j = 0; j < n; ++j)
                printf("%u", ids[j]);
            heif_release_item_references(ctx, &ids);
        }
    }
    for (unsigned owner = 1; owner <= 2; owner++) {
        heif_image_handle *master = NULL;
        OK(heif_context_get_image_handle(ctx, owner, &master));
        heif_item_id thumb[4] = {0}, simple[4] = {0}, depth[4] = {0};
        int a = heif_image_handle_get_list_of_thumbnail_IDs(master, thumb, 4);
        int b = heif_image_handle_get_list_of_auxiliary_image_IDs(
            master, LIBHEIF_AUX_IMAGE_FILTER_OMIT_DEPTH, simple, 4);
        int c = heif_image_handle_get_list_of_depth_image_IDs(master, depth, 4);
        assert(a >= 0 && b >= 0 && c >= 0);
        printf(",%d%d%d-%u%u%u,%016" PRIx64, a, b, c, thumb[0], simple[0], depth[0], pixels(master));
        heif_image_handle_release(master);
    }
    printf("\n");
}

// An app can keep a writable scratch plane and previously decoded
// pictures alive while asking a different handle for the next image.
enum retained { FIRST, BOTH, RETRY, REPORT };
static int limits(heif_context *ctx, unsigned cap, enum retained test) {
    heif_security_limits *l = heif_context_get_security_limits(ctx);
    l->max_total_memory = cap;
    heif_image_handle *a = NULL, *b = NULL;
    OK(heif_context_get_image_handle(ctx, 1, &a));
    OK(heif_context_get_image_handle(ctx, 2, &b));
    heif_image *scratch = NULL;
    OK(heif_image_create(64, 64, heif_colorspace_monochrome, heif_chroma_monochrome, &scratch));
    OK(heif_image_add_plane_safe(scratch, heif_channel_Y, 64, 64, 8, l));
    heif_image *first = NULL, *second = NULL;
    heif_error e = heif_decode_image(a, &first, heif_colorspace_RGB, heif_chroma_interleaved_RGB, NULL);
    int first_error = e.code;
    if (test == REPORT)
        printf("%u,%d/%d", cap, e.code, e.subcode);
    assert((first != NULL) == (e.code == 0));
    e = heif_decode_image(b, &second, heif_colorspace_RGB, heif_chroma_interleaved_RGB, NULL);
    if (test == REPORT)
        printf(",%d/%d", e.code, e.subcode);
    assert((second != NULL) == (e.code == 0));
    int both_error = first_error || e.code;
    if (first)
        heif_image_release(first);
    if (second)
        heif_image_release(second);
    heif_image_release(scratch);
    second = NULL;
    e = heif_decode_image(b, &second, heif_colorspace_RGB, heif_chroma_interleaved_RGB, NULL);
    if (test == REPORT)
        printf(",%d/%d", e.code, e.subcode);
    assert((second != NULL) == (e.code == 0));
    if (second) {
        size_t stride;
        const uint8_t *p = heif_image_get_plane_readonly2(second, heif_channel_interleaved, &stride);
        assert(p && stride >= 128 * 3);
        if (test == REPORT)
            printf(",%d", p[0]);
        heif_image_release(second);
    } else if (test == REPORT)
        printf(",-");
    if (test == REPORT)
        puts("");
    heif_image_handle_release(a);
    heif_image_handle_release(b);
    return test == FIRST ? first_error : test == BOTH ? both_error : (int)e.code;
}
// Probe at one-byte resolution after both compressed inputs have been read.
// Include a fresh context to distinguish packet retention from plane charges.
static void thresholds(heif_context *ctx, const char *file) {
    assert(!limits(ctx, 350000, BOTH));
    for (int i = 0; i <= 3; i++) {
        unsigned lo = 32000, hi = 350000;
        while (lo + 1 < hi) {
            unsigned mid = lo + (hi - lo) / 2;
            heif_context *current = ctx;
            if (!i) {
                current = heif_context_alloc();
                OK(heif_context_read_from_file(current, file, NULL));
            }
            int failed = limits(current, mid, i ? (enum retained)(i - 1) : FIRST);
            if (!i)
                heif_context_free(current);
            if (failed)
                lo = mid;
            else
                hi = mid;
        }
        printf("%s%u", i ? "," : "", hi);
    }
    puts("");
}

int main(int argc, char **argv) {
    assert(argc == 5 || argc == 6);
    init(argv[1]);
    heif_context *ctx = heif_context_alloc();
    if (!strcmp(argv[3], "limits")) {
        OK(heif_context_read_from_file(ctx, argv[4], NULL));
        unsigned caps[] = {64000, 125000, 150000, 220000, 300000};
        for (unsigned j = 0; j < sizeof(caps) / sizeof(*caps); j++)
            limits(ctx, caps[j], REPORT);
        thresholds(ctx, argv[4]);
    } else if (!strcmp(argv[3], "read") || !strcmp(argv[3], "append") || !strcmp(argv[3], "rollback")) {
        heif_error e = heif_context_read_from_file(ctx, argv[4], NULL);
        if (e.code)
            printf("read-error,%d/%d\n", e.code, e.subcode);
        else if (!strcmp(argv[3], "read"))
            verify(ctx);
        else {
            assert(argc == 6);
            if (!strcmp(argv[3], "append"))
                attach(ctx, APPEND);
            else {
                heif_item_id invalid[] = {2, 1};
                assert(heif_context_add_item_references(ctx, TAG("auxl"), 4, invalid, 2).code);
                assert(heif_context_add_item_reference(ctx, TAG("thmb"), 4, 2).code);
                assert(heif_context_add_item_reference(ctx, TAG("auxl"), 5, 3).code);
                assert(heif_context_add_item_reference(ctx, TAG("auxl"), 5, 5).code);
            }
            // The C writer does not serialize an imported context.
            // Verify the in-memory edit and the explicit refusal separately.
            verify(ctx);
            e = heif_context_write_to_file(ctx, argv[5]);
            printf("write,%d/%d\n", e.code, e.subcode);
            assert(e.code);
        }
    } else
        create(ctx, !strcmp(argv[2], "avif"), argv[3], argv[4]);
    heif_context_free(ctx);
    heif_deinit();
}
