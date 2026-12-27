// SPDX-License-Identifier: LGPL-3.0-or-later
// A bounded FIFO with selectable decoder latency. It records the compressed
// bytes (including injected configuration) and returns one 64x64 luma plane.
#include "author.h"
#include <libheif/heif_plugin.h>
#include <libheif/heif_sequences.h>

typedef struct {
    unsigned format, count, drained, fed, queue[64], alpha;
} buffer;
static unsigned delay, created, released, pushed, polls, flushed, bad_flush, drop_all, reverse_pair;
static unsigned bad_push, bad_poll;
static unsigned paired, alpha_delay, bad_alpha_flush;
static unsigned hash = 2166136261u;
static heif_compression_format only;
static int supports(heif_compression_format f) {
    if (only) return f == only ? 200 : 0;
    return f == heif_compression_AV1 || f == heif_compression_HEVC;
}
static int accepts(const heif_decoder_plugin_compressed_format_description *d) {
    return supports(d->format);
}
static const char *name(void) { return "P14.1 sequence decoder"; }
static heif_error legacy(void **out) {
    (void)out;
    abort();
}
static heif_error open_stream(void **out, const heif_decoder_plugin_options *opts) {
    assert(supports(opts->format) && opts->strict_decoding == 1 && opts->num_threads == 2);
    assert(opts->limits && opts->limits->max_sequence_frames);
    buffer *b = calloc(1, sizeof(*b));
    assert(b);
    b->format = opts->format;
    b->alpha = paired && (created % 2);
    *out = b;
    created++;
    return heif_error_success;
}
static heif_error push(void *state, const void *bytes, size_t n, uintptr_t sample) {
    buffer *b = state;
    assert(bytes && n && !b->drained && b->count < 64 && sample < 64);
    pushed++;
    if (bad_push)
        return (heif_error){heif_error_Decoder_plugin_error, heif_suberror_Unspecified, "test push error"};
    b->queue[b->count++] = (unsigned)sample;
    hash = (hash ^ (unsigned)sample) * 16777619u;
    for (size_t i = 0; i < n; ++i)
        hash = (hash ^ ((const uint8_t *)bytes)[i]) * 16777619u;
    return heif_error_success;
}
static heif_error flush(void *state) {
    buffer *b = state;
    assert(!b->drained);
    b->drained = 1;
    flushed++;
    if (bad_flush || (bad_alpha_flush && b->alpha))
        return (heif_error){heif_error_Decoder_plugin_error, heif_suberror_Unspecified, "test drain error"};
    return heif_error_success;
}
static void close_stream(void *p) {
    released++;
    free(p);
}
static heif_error poll_stream(void *p, heif_image **out, uintptr_t *user, const heif_security_limits *limits) {
    buffer *b = p;
    assert(limits && limits->max_sequence_frames && out && !*out && user);
    polls++;
    if (bad_poll)
        return (heif_error){heif_error_Decoder_plugin_error, heif_suberror_Unspecified, "test poll error"};
    if (drop_all || !b->count || (!b->drained && b->count <= (b->alpha ? alpha_delay : delay)))
        return heif_error_success;
    unsigned slot = reverse_pair && b->count >= 2 && (b->queue[0] % 2 == 0) &&
                    b->queue[1] == b->queue[0] + 1 ? 1 : 0;
    *user = b->queue[slot];
    memmove(b->queue + slot, b->queue + slot + 1, (--b->count - slot) * sizeof(unsigned));
    OK(heif_image_create(64, 64, heif_colorspace_monochrome, heif_chroma_monochrome, out));
    OK(heif_image_add_plane(*out, heif_channel_Y, 64, 64, 8));
    size_t stride;
    uint8_t *y = heif_image_get_plane2(*out, heif_channel_Y, &stride);
    assert(y && stride >= 64);
    for (int j = 0; j < 64; j++)
        memset(y + j * stride, (int)(b->format * 40 + *user + b->alpha * 30), 64);
    return heif_error_success;
}

static heif_error fallback_push(void *state, const void *bytes, size_t n) {
    buffer *b = state;
    return push(state, bytes, n, b->fed++ % 3);
}
static heif_error fallback_next(void *state, heif_image **out, const heif_security_limits *limits) {
    uintptr_t sample = 0;
    return poll_stream(state, out, &sample, limits);
}

static heif_decoder_plugin plugin = {
    .plugin_api_version = 6,
    .id_name = "p141b-delayed",
    .get_plugin_name = name,
    .does_support_format = supports,
    .does_support_format2 = accepts,
    .new_decoder = legacy,
    .new_decoder2 = open_stream,
    .free_decoder = close_stream,
    .push_data = fallback_push,
    .decode_next_image = fallback_next,
    .push_data2 = push,
    .flush_data = flush,
    .decode_next_image2 = poll_stream
};

static void write_track(heif_context *c, const char *file, int heic, unsigned n, unsigned passes, int alpha) {
    heif_encoder *encoder = NULL;
    OK(heif_context_get_encoder_for_format(c, heic ? heif_compression_HEVC : heif_compression_AV1, &encoder));
    heif_context_set_sequence_timescale(c, 1000);
    heif_context_set_number_of_sequence_repetitions(c, passes);
    heif_track_options *opts = heif_track_options_alloc();
    heif_track_options_set_timescale(opts, 1000);
    heif_track_options_set_interleaved_sample_aux_infos(opts, 0);
    heif_track_options_enable_sample_gimi_content_ids(opts, heif_sample_aux_info_presence_optional);
    heif_sequence_encoding_options *so = heif_sequence_encoding_options_alloc();
    so->save_alpha_channel = alpha;
    so->gop_structure = heif_sequence_gop_structure_intra_only;
    heif_track *v = NULL;
    OK(heif_context_add_visual_sequence_track(c, 64, 64, heif_track_type_image_sequence, opts, so, &v));
    for (unsigned i = 0; i < n; ++i) {
        heif_image *im = NULL;
        OK(heif_image_create(64, 64, heif_colorspace_RGB, alpha ? heif_chroma_interleaved_RGBA : heif_chroma_interleaved_RGB, &im));
        OK(heif_image_add_plane(im, heif_channel_interleaved, 64, 64, 8));
        size_t stride;
        uint8_t *data = heif_image_get_plane2(im, heif_channel_interleaved, &stride);
        fill(data, stride, 64, 64, 3 + alpha);
        if (i % 3 == 1)
            for (int row = 0; row < 64; row++) memset(data + row * stride, 70, 64 * (3 + alpha));
        heif_image_set_duration(im, 40 + i);
        char message[32];
        snprintf(message, sizeof message, "F%u", i);
        heif_image_set_gimi_sample_content_id(im, message);
        OK(heif_track_encode_sequence_image(v, im, encoder, so));
        heif_image_release(im);
    }
    OK(heif_track_encode_end_of_sequence(v, encoder));
    OK(heif_context_write_to_file(c, file));
    heif_track_release(v);
    heif_encoder_release(encoder);
    heif_track_options_release(opts);
    heif_sequence_encoding_options_release(so);
}

int main(int argc, char **argv) {
    assert(argc >= 4);
    init(argv[1]);
    heif_context *ctx = heif_context_alloc();
    const char *mode = argv[2];
    if (!strcmp(mode, "write") || !strcmp(mode, "write-alpha")) {
        assert(argc == 7);
        write_track(ctx, argv[3], !strcmp(argv[4], "heic"), atoi(argv[5]), atoi(argv[6]), !strcmp(mode, "write-alpha"));
        heif_context_free(ctx);
        heif_deinit();
        return 0;
    }
    plugin.plugin_api_version = !strcmp(mode, "v5") ? 5 : !strcmp(mode, "v4") ? 4 : 6;
    if (!strcmp(mode, "fallback")) {
        plugin.push_data2 = NULL;
        plugin.decode_next_image2 = NULL;
    }
    const int builtin = !strcmp(mode, "builtin");
    const int automatic = !strcmp(mode, "auto");
    if (automatic || !strcmp(mode, "partial")) {
        assert(argc == 5);
        only = !strcmp(argv[4], "heic") ? heif_compression_HEVC : heif_compression_AV1;
    }
    if (!builtin) OK(heif_register_decoder_plugin(&plugin));
    OK(heif_context_read_from_file(ctx, argv[3], NULL));
    heif_track *tracks[2] = {heif_context_get_track(ctx, 0), heif_context_get_track(ctx, 0)};
    assert(tracks[0] && tracks[1]);
    heif_context_free(ctx);
    heif_decoding_options *o = heif_decoding_options_alloc();
    if (!builtin && !automatic) o->decoder_id = "p141b-delayed";
    o->strict_decoding = 1;
    o->num_codec_threads = 2;
    bad_push = !strcmp(mode, "push-error");
    bad_poll = !strcmp(mode, "poll-error");
    bad_flush = !strcmp(mode, "flush-error");
    drop_all = !strcmp(mode, "empty");
    reverse_pair = !strcmp(mode, "reorder");
    delay = !strcmp(mode, "immediate") ? 0 : !strcmp(mode, "drain") ? 64 : 1;
    bad_alpha_flush = !strcmp(mode, "alpha-error");
    paired = !strcmp(mode, "color-late") || !strcmp(mode, "alpha-late") || bad_alpha_flush;
    if (paired) {
        delay = !strcmp(mode, "color-late") ? 6 : 0;
        alpha_delay = delay ? 0 : 6;
    }
    unsigned frames = 0;
    int end_code = -1, end_subcode = -1;
    for (int i = 0; i < 75; i++) {
        o->ignore_sequence_editlist = !strcmp(mode, "once") || (!strcmp(mode, "resume") && i <= 3);
        if (!strcmp(mode, "skip") && i == 1) {
            heif_raw_sequence_sample *sample = NULL;
            OK(heif_track_get_next_raw_sequence_sample(tracks[1], &sample));
            printf("skip.%u ", heif_raw_sequence_sample_get_duration(sample));
            heif_raw_sequence_sample_release(sample);
            continue;
        }
        heif_image *im = NULL;
        heif_error err = heif_track_decode_next_image(tracks[i % 2], &im, heif_colorspace_undefined,
                                                      heif_chroma_undefined, o);
        if (err.code) {
            assert(!im);
            if (!strcmp(mode, "resume") && i == 3) {
                assert(err.code == heif_error_End_of_sequence);
                printf("pause ");
                continue;
            }
            end_code = err.code;
            end_subcode = err.subcode;
            break;
        }
        int stride;
        const uint8_t *y = heif_image_get_plane_readonly(im, heif_channel_Y, &stride);
        assert(y && stride >= 64);
        if (paired || !strcmp(mode, "alpha")) {
            const uint8_t *a = heif_image_get_plane_readonly(im, heif_channel_Alpha, &stride);
            assert(a && stride >= 64 && a[0] == y[0] + (paired ? 30 : 0));
        }
        const char *label = heif_image_get_gimi_sample_content_id(im);
        printf("%d.%u.%s ", y[0], heif_image_get_duration(im), label ? label : "-");
        if (label) heif_string_release(label);
        heif_image_release(im);
        ++frames;
    }
    heif_track_release(tracks[1]);
    heif_track_release(tracks[0]);
    heif_decoding_options_free(o);
    heif_deinit();
    assert(end_code >= 0 && released == created);
    if (only || builtin) assert(!created);
    else assert(created || !strcmp(mode, "v4"));
    printf(",%u,%d/%d,%u,%u,%u,%u,%u,%08x\n", frames, end_code, end_subcode, created, pushed, polls, flushed, released, hash);
    return 0;
}
