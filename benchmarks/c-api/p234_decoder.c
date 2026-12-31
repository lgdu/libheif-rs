// SPDX-License-Identifier: LGPL-3.0-or-later
// Compile once with the original headers. Pass the same two plugins and
// streams to both libraries. No private API or implementation type is used.
#include "author.h"
#include <libheif/heif_plugin.h>
#include <libheif/heif_sequences.h>

enum { frames = 7, plane = 64 * 64 + 15 };
static int api, movie, scratch, loose, fail_lane, fail_at, failed, opened, closed;
static const char *order[2];
static unsigned char prefix[2][4096];
static size_t length[2];
static unsigned armed, faults, watching;
static void trace_input(int lane, const uint8_t *data, size_t n, uintptr_t user);
static void trace_event(int lane, int what);

typedef struct {
    int lane, index, drained;
    unsigned seen;
    const heif_security_limits *limits;
    heif_image *cache[2];
} decoder;

static int supports(heif_compression_format fmt) { return fmt == heif_compression_HEVC ? 150 : 0; }
static int query(const heif_decoder_plugin_compressed_format_description *d) { return supports(d->format); }
static const char *name(void) { return "P23 canvas decoder"; }
static heif_error legacy(void **s) {
    (void)s;
    abort();
}
static heif_error make(void **out, const heif_decoder_plugin_options *options) {
    assert(options && options->format == heif_compression_HEVC);
    decoder *d = calloc(1, sizeof(*d));
    assert(d);
    if (api == 6) {
        d->limits = options->limits;
        assert(d->limits && d->limits->max_sequence_frames == 19);
    }
    d->lane = -1;
    opened++;
    *out = d;
    return heif_error_success;
}
static void destroy(void *state) {
    decoder *d = state;
    for (int i = 0; i < 2; ++i)
        if (d->cache[i])
            heif_image_release(d->cache[i]);
    free(d);
    closed++;
}
static heif_error push(void *state, const void *data, size_t n, uintptr_t user) {
    decoder *d = state;
    assert(user < frames && !d->drained && data && n > 4);
    if (!movie)
        d->lane = 0;
    if (d->lane < 0) {
        assert(!user);
        for (int i = 0; i < 2; ++i)
            if (n >= length[i] && !memcmp((const uint8_t *)data + n - length[i], prefix[i], length[i])) {
                assert(d->lane < 0);
                d->lane = i;
            }
        assert(d->lane >= 0);
    }
    if (watching) {
        assert(!(d->seen & (1u << user)));
        trace_input(d->lane, data, n, user);
    }
    d->seen |= 1u << user;
    return heif_error_success;
}
static heif_error flush(void *state) {
    decoder *d = state;
    assert(!d->drained);
    if (watching) {
        assert(d->seen == (1u << frames) - 1);
        trace_event(d->lane, 7);
    }
    d->drained = 1;
    return heif_error_success;
}
static heif_error canvas(heif_image **out, const heif_security_limits *limits) {
    OK(heif_image_create(64, 64, heif_colorspace_monochrome, heif_chroma_monochrome, out));
    heif_security_limits copy;
    if (limits && loose) {
        copy = *limits;
        copy.parent = limits->parent ? limits->parent : limits;
        copy.max_total_memory = 1 << 24;
        limits = &copy;
    }
    heif_error rc = limits ? heif_image_add_plane_safe(*out, heif_channel_Y, 64, 64, 8, limits)
                           : heif_image_add_plane(*out, heif_channel_Y, 64, 64, 8);
    if (rc.code) {
        heif_image_release(*out);
        *out = NULL;
    }
    return rc;
}
#include "p234_pool.h"

static heif_error poll_frame(void *state, heif_image **out, uintptr_t *user,
                             const heif_security_limits *limits) {
    decoder *d = state;
    uintptr_t still_user = 0;
    if (!movie && !user)
        user = &still_user;
    assert(out && !*out && user);
    (void)limits;
    if (d->lane < 0 || d->index == frames || (d->index == frames - 1 && !d->drained))
        return heif_error_success;
    *user = movie ? order[d->lane][d->index] - '0' : 0;
    if (!(d->seen & (1u << *user)))
        return heif_error_success;
    for (int i = 0; i < scratch; ++i)
        if (!d->cache[i]) {
            heif_error rc = canvas(&d->cache[i], d->limits);
            if (rc.code)
                return rc;
        }
    // The codec has already dequeued the picture. If the allocation
    // fails, a second poll of this session would give the next picture.
    int slot = d->index++;
    if (watching && slot == frames - 1 && (armed & (1u << d->lane)) && !(faults & (1u << d->lane))) {
        assert(d->drained);
        faults |= 1u << d->lane;
        trace_event(d->lane, 8);
        return (heif_error){heif_error_Memory_allocation_error, heif_suberror_Security_limit_exceeded,
                            "last picture dequeued"};
    }
    if (movie && d->lane == fail_lane && slot == fail_at && !failed) {
        failed = 1;
        return (heif_error){heif_error_Memory_allocation_error, heif_suberror_Security_limit_exceeded,
                            "picture dequeued"};
    }
    if (with_pool)
        pool(d->limits, 0);
    heif_error rc = canvas(out, d->limits);
    if (with_pool)
        pool(d->limits, 1);
    if (!rc.code) {
        size_t stride;
        uint8_t *p = heif_image_get_plane2(*out, heif_channel_Y, &stride);
        assert(p && stride >= 64);
        for (unsigned y = 0; y < 64; ++y)
            memset(p + stride * y, 32 + 128 * d->lane + (int)*user, 64);
    }
    return rc;
}
static heif_decoder_plugin plugin;
static heif_decoding_options *opts;

static heif_context *open_file(const char *file, unsigned cap) {
    heif_context *ctx = heif_context_alloc();
    heif_security_limits *limits = heif_context_get_security_limits(ctx);
    limits->max_sequence_frames = 19;
    limits->max_total_memory = cap;
    OK(heif_context_read_from_file(ctx, file, NULL));
    return ctx;
}

static int value(const heif_image *img, heif_channel ch) {
    if (!img)
        return -1;
    size_t stride;
    const uint8_t *p = heif_image_get_plane_readonly2(img, ch, &stride);
    assert(p && stride >= 64 && p[0] == p[63 * stride + 63]);
    return p[0];
}

// Search the first accepted byte count, including held *other* canvases.
// Every attempt gets its own accounting root and independently frees it.
static int decode_at(unsigned cap, int held, int packed) {
    heif_context *ctx = open_file("still.heic", cap);
    heif_image_handle *h = NULL;
    OK(heif_context_get_primary_image_handle(ctx, &h));
    heif_image *other[2] = {NULL}, *out = NULL;
    heif_error rc = heif_error_success;
    for (int i = 0; i < held && !rc.code; ++i)
        rc = canvas(&other[i], heif_context_get_security_limits(ctx));
    if (!rc.code)
        rc = heif_decode_image(h, &out, packed ? heif_colorspace_RGB : heif_colorspace_undefined,
                               packed ? heif_chroma_interleaved_RGB : heif_chroma_undefined, opts);
    if (rc.code) {
        assert(!out && rc.code == 6 && rc.subcode == 1000);
    } else {
        assert(out);
        if (!packed)
            assert(value(out, heif_channel_Y) == 32);
        heif_image_release(out);
    }
    heif_image_handle_release(h);
    for (int i = 0; i < held; ++i)
        if (other[i])
            heif_image_release(other[i]);
    heif_context_free(ctx);
    assert(opened == closed);
    return !rc.code;
}

static void still(void) {
    movie = 0;
    for (loose = 0; loose <= (api == 6); ++loose)
        for (scratch = 0; scratch <= 2; scratch += 2)
            for (int held = 0; held <= 2; held += 2)
                for (int rgb = 0; rgb < 2; ++rgb) {
                    unsigned low = 1, high = 1 << 17;
                    while (high - low > 1) {
                        unsigned middle = (high + low) / 2;
                        if (decode_at(middle, held, rgb))
                            high = middle;
                        else
                            low = middle;
                    }
                    int below = decode_at(low, held, rgb);
                    int exact = decode_at(high, held, rgb);
                    printf("still,%d,%d,%d,%d,%d,%u,%d,%d\n", api, loose, scratch, held, rgb, high, below,
                           exact);
                    fflush(stdout);
                }
}

static heif_error read_next(heif_track *t, heif_image **img) {
    return heif_track_decode_next_image(t, img, heif_colorspace_undefined, heif_chroma_undefined, opts);
}

static void replay(int lane, int slot, int pressure) {
    movie = 1;
    loose = 0;
    scratch = 1;
    failed = 0;
    fail_lane = lane;
    fail_at = slot;
    heif_context *ctx = open_file("movie.heics", pressure ? (api == 6 ? 8 : 6) * plane + 2048 : 1 << 20);
    heif_track *a = heif_context_get_track(ctx, 0), *b = heif_context_get_track(ctx, 0);
    assert(a && b);
    heif_image *first = NULL;
    for (int i = 0; i < slot; ++i) {
        heif_image *img = NULL;
        OK(read_next(i % 2 ? b : a, &img));
        assert(value(img, heif_channel_Y) == 32 + order[0][i] - '0');
        assert(value(img, heif_channel_Alpha) == 160 + order[1][i] - '0');
        if (!i)
            first = img;
        else
            heif_image_release(img);
    }
    heif_image *other[4] = {NULL};
    for (int i = 0; i < pressure; ++i)
        OK(canvas(&other[i], heif_context_get_security_limits(ctx)));
    heif_image *img = NULL;
    heif_error err = read_next(a, &img);
    if (err.code)
        assert(!img);
    heif_track_release(a);
    for (int i = 0; i < pressure; ++i)
        heif_image_release(other[i]);
    if (first) {
        assert(value(first, heif_channel_Y) == 32);
        assert(value(first, heif_channel_Alpha) == 160);
        heif_image_release(first);
    }
    if (err.code)
        heif_context_free(ctx);
    heif_error retry = err.code ? read_next(b, &img) : heif_error_success;
    int y = value(img, heif_channel_Y), alpha = value(img, heif_channel_Alpha);
    unsigned dt = img ? heif_image_get_duration(img) : 0;
    printf("movie,%d,%d,%d,%d,%d,%d/%d,%d/%d,%d,%d,%u", api, lane, slot, pressure, failed, err.code,
           err.subcode, retry.code, retry.subcode, y, alpha, dt);
    if (img)
        heif_image_release(img);
    unsigned rest = 0;
    heif_error end = retry;
    if (!retry.code)
        for (; rest < frames; ++rest) {
            img = NULL;
            end = read_next(b, &img);
            if (end.code)
                break;
            printf(",%d.%d.%u", value(img, heif_channel_Y), value(img, heif_channel_Alpha),
                   heif_image_get_duration(img));
            heif_image_release(img);
        }
    heif_track_release(b);
    if (!err.code)
        heif_context_free(ctx);
    printf(",%d/%d\n", end.code, end.subcode);
    fflush(stdout);
    assert(opened == closed);
}
#include "p234_pause.h"
int main(int argc, char **argv) {
    assert(argc == 5 || argc == 7 || argc == 6);
    init(argv[1]);
    api = atoi(argv[2]);
    assert(api == 5 || api == 6);
    for (int i = 0; i < 2; ++i) {
        FILE *f = fopen(i ? "mask" : "color", "rb");
        assert(f);
        length[i] = fread(prefix[i], 1, sizeof(prefix[i]), f);
        assert(length[i] && feof(f));
        fclose(f);
        order[i] = argv[3 + i];
        assert(strlen(order[i]) == frames);
    }
    plugin = (heif_decoder_plugin){.plugin_api_version = api,
                                   .id_name = "p234",
                                   .get_plugin_name = name,
                                   .does_support_format = supports,
                                   .does_support_format2 = query,
                                   .new_decoder = legacy,
                                   .new_decoder2 = make,
                                   .free_decoder = destroy,
                                   .push_data2 = push,
                                   .flush_data = flush,
                                   .decode_next_image2 = poll_frame};
    int builtin = argc == 6 && !strcmp(argv[5], "builtin");
    if (!builtin)
        OK(heif_register_decoder_plugin(&plugin));
    opts = heif_decoding_options_alloc();
    if (!builtin)
        opts->decoder_id = "p234";
    if (argc == 6) {
        assert(builtin || !strcmp(argv[5], "pause"));
        callback_cases(builtin);
    } else if (argc == 7) {
        unsigned count = workers * per_worker;
        unsigned cap = (count + 1) * plane + atoi(argv[5]) - atoi(argv[6]);
        heif_context *ctx = open_file("still.heic", cap);
        heif_image_handle *h = NULL;
        OK(heif_context_get_primary_image_handle(ctx, &h));
        unsigned before = high_water_kib();
        with_pool = 1;
        heif_image *out = NULL;
        heif_error rc = heif_decode_image(h, &out, heif_colorspace_undefined, heif_chroma_undefined, opts);
        unsigned after = high_water_kib();
        if (rc.code)
            assert(!out);
        else {
            assert(value(out, heif_channel_Y) == 32);
            heif_image_release(out);
            out = NULL;
        }
        with_pool = 0;
        OK(heif_decode_image(h, &out, heif_colorspace_undefined, heif_chroma_undefined, opts));
        heif_image_handle_release(h);
        heif_context_free(ctx);
        assert(opened == closed && value(out, heif_channel_Y) == 32);
        heif_image_release(out);
        printf("%u,%u,%u,%u,%d/%d,32,%u,%u\n", workers, count, count * plane, cap, rc.code, rc.subcode,
               before, after);
    } else {
        still();
        for (int lane = 0; lane < 2; ++lane)
            for (int slot = 0; slot < frames; ++slot)
                replay(lane, slot, 0);
        for (int n = 1; n <= 4; ++n)
            replay(-1, 2, n);
    }
    heif_decoding_options_free(opts);
    heif_deinit();
    return 0;
}
