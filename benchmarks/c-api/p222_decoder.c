// SPDX-License-Identifier: LGPL-3.0-or-later
// Two equal-priority decoder plugins selected by ID. The callbacks model
// reordering and delayed output, not the codec's transform or prediction.
#include "author.h"
#include <libheif/heif_plugin.h>
#include <libheif/heif_sequences.h>

enum { N = 7 };
static unsigned order[N], expected, made[7], dropped[7], drains[7], delivered[7], submitted[7];
typedef struct {
    unsigned api, seen, output, drained;
    const heif_security_limits *limits;
} Session;

static int support(heif_compression_format f) { return f == heif_compression_HEVC ? 150 : 0; }
static int accept(const heif_decoder_plugin_compressed_format_description *d) {
    return support(d->format);
}
static heif_error legacy(void **state) {
    (void)state;
    abort();
}
static heif_error create(void **out, const heif_decoder_plugin_options *opts, unsigned api) {
    assert(api == expected && opts && opts->format == heif_compression_HEVC);
    assert(opts->strict_decoding && opts->num_threads == 2);
    Session *s = calloc(1, sizeof *s);
    assert(s);
    s->api = api;
    if (api == 6) {
        // Version 5 has no pointer beyond num_threads.
        assert(opts->limits && opts->limits->max_sequence_frames == 19);
        s->limits = opts->limits;
    }
    made[api]++;
    *out = s;
    return heif_error_success;
}
static const char *v5(void) { return "p222 version 5"; }
static const char *v6(void) { return "p222 version 6"; }
static heif_error create5(void **p, const heif_decoder_plugin_options *o) { return create(p, o, 5); }
static heif_error create6(void **p, const heif_decoder_plugin_options *o) { return create(p, o, 6); }
static void drop(void *ctx) {
    Session *s = ctx;
    if (s->limits)
        assert(s->limits->max_sequence_frames == 19);
    dropped[s->api]++;
    free(s);
}
static heif_error packet(void *ctx, const void *bytes, size_t size, uintptr_t user) {
    Session *s = ctx;
    assert(!s->drained && size > 4 && bytes && user < N && !(s->seen & (1u << user)));
    s->seen |= 1u << user;
    submitted[s->api]++;
    return heif_error_success;
}
static heif_error flush(void *ctx) {
    Session *s = ctx;
    assert(!s->drained);
    drains[s->api]++;
    s->drained = 1;
    return heif_error_success;
}
static heif_error poll_frame(void *ctx, heif_image **out, uintptr_t *user,
                             const heif_security_limits *limits) {
    Session *s = ctx;
    assert(limits && limits->max_sequence_frames == 19);
    if (s->limits)
        assert(s->limits->max_sequence_frames == limits->max_sequence_frames);
    assert(out && !*out && user);
    if (s->output == N || (s->output == N - 1 && !s->drained) || !(s->seen & (1u << order[s->output])))
        return heif_error_success;
    *user = order[s->output];
    OK(heif_image_create(64, 64, heif_colorspace_monochrome, heif_chroma_monochrome, out));
    heif_error added = s->api == 6 ? heif_image_add_plane_safe(*out, heif_channel_Y, 64, 64, 8, s->limits)
                                   : heif_image_add_plane(*out, heif_channel_Y, 64, 64, 8);
    if (added.code) {
        heif_image_release(*out);
        *out = NULL;
        return added;
    }
    s->output++;
    size_t stride;
    uint8_t *p = heif_image_get_plane2(*out, heif_channel_Y, &stride);
    assert(p && stride >= 64);
    for (int y = 0; y < 64; y++)
        memset(p + y * stride, (int)(s->api * 16 + *user), 64);
    delivered[s->api]++;
    return heif_error_success;
}

static heif_decoder_plugin plugin[2];
static void register_version(unsigned api) {
    heif_decoder_plugin *p = &plugin[api - 5];
    *p = (heif_decoder_plugin){.plugin_api_version = (int)api,
                               .id_name = api == 5 ? "p222-v5" : "p222-v6",
                               .get_plugin_name = api == 5 ? v5 : v6,
                               .does_support_format = support,
                               .does_support_format2 = accept,
                               .new_decoder = legacy,
                               .new_decoder2 = api == 5 ? create5 : create6,
                               .free_decoder = drop,
                               .push_data2 = packet,
                               .flush_data = flush,
                               .decode_next_image2 = poll_frame};
    OK(heif_register_decoder_plugin(p));
}

static void playback(const char *path, unsigned api, int stop) {
    expected = api;
    heif_context *ctx = heif_context_alloc();
    heif_context_get_security_limits(ctx)->max_sequence_frames = 19;
    OK(heif_context_read_from_file(ctx, path, NULL));
    heif_track *a = heif_context_get_track(ctx, 0);
    heif_track *b = heif_context_get_track(ctx, 0);
    assert(a && b);
    heif_context_free(ctx);
    heif_decoding_options *o = heif_decoding_options_alloc();
    o->strict_decoding = 1;
    o->num_codec_threads = 2;
    o->decoder_id = plugin[api - 5].id_name;
    heif_image *retained = NULL;
    printf("%u,%d,", api, stop);
    int count = 0;
    while (count <= N) {
        heif_image *image = NULL;
        heif_error e = heif_track_decode_next_image(count % 2 ? b : a, &image, heif_colorspace_undefined,
                                                    heif_chroma_undefined, o);
        if (e.code) {
            assert(!image);
            printf(",%d/%d", e.code, e.subcode);
            break;
        }
        assert(image && count < N);
        size_t stride;
        const uint8_t *p = heif_image_get_plane_readonly2(image, heif_channel_Y, &stride);
        assert(p && stride >= 64 && p[0] == api * 16 + order[count]);
        printf("%s%u.%u", count ? " " : "", order[count], heif_image_get_duration(image));
        if (count == 0)
            retained = image;
        else
            heif_image_release(image);
        count++;
        if (stop && count == 3) {
            printf(",stop");
            break;
        }
    }
    heif_track_release(a);
    heif_track_release(b);
    heif_decoding_options_free(o);
    assert(made[api] && dropped[api] == made[api]);
    assert(retained);
    size_t stride;
    const uint8_t *pixels = heif_image_get_plane_readonly2(retained, heif_channel_Y, &stride);
    assert(pixels && stride >= 64 && pixels[63 * stride + 63] == api * 16 + order[0]);
    heif_image_release(retained);
    printf(",%u,%u,%u,%u,%u\n", made[api], submitted[api], delivered[api], drains[api], dropped[api]);
    fflush(stdout);
}

// Keep returned images alive through a second handle. Report the frame
// seen after clearing the live set, independently of either library's policy.
static void capped(const char *path, unsigned api, unsigned limit) {
    expected = api;
    heif_context *ctx = heif_context_alloc();
    heif_security_limits *limits = heif_context_get_security_limits(ctx);
    limits->max_sequence_frames = 19;
    limits->max_total_memory = limit;
    OK(heif_context_read_from_file(ctx, path, NULL));
    heif_track *a = heif_context_get_track(ctx, 0), *b = heif_context_get_track(ctx, 0);
    assert(a && b);
    heif_decoding_options *o = heif_decoding_options_alloc();
    o->strict_decoding = 1;
    o->num_codec_threads = 2;
    o->decoder_id = api == 0 ? "libde265" : plugin[api - 5].id_name;
    heif_image *held[N] = {NULL};
    heif_error e = heif_error_success;
    unsigned i = 0;
    for (; i < N; i++) {
        e = heif_track_decode_next_image(i % 2 ? b : a, &held[i], heif_colorspace_undefined,
                                         heif_chroma_undefined, o);
        if (e.code) {
            assert(!held[i]);
            break;
        }
        assert(held[i]);
    }
    printf("%u,%u,%u,%d/%d", api, limit, i, e.code, e.subcode);
    for (unsigned j = 0; j < i; j++)
        heif_image_release(held[j]);
    heif_image *next = NULL;
    e = heif_track_decode_next_image(a, &next, heif_colorspace_undefined, heif_chroma_undefined, o);
    int y = -1;
    if (next) {
        size_t stride;
        const uint8_t *plane = heif_image_get_plane_readonly2(next, heif_channel_Y, &stride);
        assert(plane && stride >= 64);
        y = plane[0];
    }
    printf(",%d/%d,%d,%u\n", e.code, e.subcode, y, next ? heif_image_get_duration(next) : 0);
    heif_track_release(a);
    heif_track_release(b);
    heif_context_free(ctx);
    heif_decoding_options_free(o);
    if (next)
        heif_image_release(next);
    assert(made[api] == dropped[api]);
}

int main(int argc, char **argv) {
    assert(argc == 5 || argc == 6);
    init(argv[1]);
    assert(strlen(argv[3]) == N);
    for (int i = 0; i < N; i++) {
        order[i] = (unsigned)(argv[3][i] - '0');
        assert(order[i] < N);
    }
    const unsigned first = atoi(argv[4]);
    assert(first == 5 || first == 6);
    register_version(first);
    register_version(11 - first);
    if (argc == 6) {
        capped(argv[2], 0, 42000);
        capped(argv[2], 5, 10000);
        capped(argv[2], 6, 10000);
    } else
        for (unsigned stop = 0; stop < 2; stop++) {
            playback(argv[2], 5, stop);
            playback(argv[2], 6, stop);
        }
    heif_deinit();
}
