// SPDX-License-Identifier: LGPL-3.0-or-later
// Use independent encoder instances for colour and Alpha. Each instance
// replays the FFmpeg packets for its input class with its own output delay.
#include "author.h"
#include <libheif/heif_plugin.h>
#include <libheif/heif_sequences.h>

enum { COLOR, ALPHA, N };
typedef struct {
    int quality, lossless, logging, workers, flag;
    char label[16];
    unsigned started, submitted, emitted, drains, delay, part, ready, reorder;
    FILE *input;
    uint8_t data[65536];
} lane;

static lane lanes[N];
static const char *mode;
static unsigned created, freed;
static int layered(void) { return !strncmp(mode, "layered-", 8); }
static unsigned frames(void) { return layered() ? 14 : 4; }
static unsigned duration(unsigned nr) { return strstr(mode, "-cfr") ? 40 : 40 + nr % 4; }
static uint8_t value(int plane, int x, int y, unsigned nr) {
    if (plane == 0) return 18 + (x * 5 + y * 9 + 20 * nr) % 215;
    if (plane == 1) return 97 + nr;
    if (plane == 2) return 163 - nr;
    return x + 2 * y + 16 * nr;
}
static heif_error plugin_failure(void) {
    return (heif_error){heif_error_Encoder_plugin_error, heif_suberror_Unspecified, "deliberate plugin failure"};
}
static const char *name(void) { return "P14.1 independent planes"; }
static heif_error create(void **out) {
    assert(created < N);
    *out = &lanes[created++];
    return heif_error_success;
}
static void destroy(void *p) {
    assert(p == &lanes[COLOR] || p == &lanes[ALPHA]);
    freed++;
}
static void query(void *p, heif_colorspace *space, heif_chroma *chroma) {
    assert(p);
    if (*space != heif_colorspace_monochrome) {
        *space = heif_colorspace_YCbCr;
        *chroma = heif_chroma_420;
    }
}
#define DEDICATED(field) \
static heif_error set_##field(void *p, int v) { \
    ((lane *)p)->field = v; return heif_error_success; \
} \
static heif_error get_##field(void *p, int *v) { \
    *v = ((lane *)p)->field; return heif_error_success; \
}
DEDICATED(quality)
DEDICATED(lossless)
DEDICATED(logging)
static const heif_encoder_parameter **list(void *p) {
    (void)p;
    static const heif_encoder_parameter i = {.version=2,.name="workers",.type=heif_encoder_parameter_type_integer};
    static const heif_encoder_parameter b = {.version=2,.name="flag",.type=heif_encoder_parameter_type_boolean};
    static const heif_encoder_parameter s = {.version=2,.name="label",.type=heif_encoder_parameter_type_string};
    static const heif_encoder_parameter *params[] = {&i, &b, &s, NULL};
    return params;
}
static heif_error set_int(void *p, const char *key, int value) {
    assert(!strcmp(key, "workers"));
    ((lane *)p)->workers = value;
    return heif_error_success;
}
static heif_error get_int(void *p, const char *key, int *value) {
    assert(!strcmp(key, "workers"));
    *value = ((lane *)p)->workers;
    return heif_error_success;
}
static heif_error set_bool(void *p, const char *key, int value) {
    assert(!strcmp(key, "flag"));
    ((lane *)p)->flag = value;
    return heif_error_success;
}
static heif_error get_bool(void *p, const char *key, int *value) {
    assert(!strcmp(key, "flag"));
    *value = ((lane *)p)->flag;
    return heif_error_success;
}
static heif_error set_string(void *p, const char *key, const char *value) {
    assert(!strcmp(key, "label"));
    snprintf(((lane *)p)->label, sizeof(((lane *)p)->label), "%s", value);
    return heif_error_success;
}
static heif_error get_string(void *p, const char *key, char *value, int size) {
    assert(!strcmp(key, "label") && size >= 5);
    snprintf(value, (size_t)size, "%s", ((lane *)p)->label);
    return heif_error_success;
}

static heif_error start(void *p, const heif_image *im, heif_image_input_class cls,
                        uint32_t n, uint32_t d, const heif_sequence_encoding_options *opts) {
    lane *x = p;
    assert(im && n == 40 && d == 1000 && opts);
    assert(x == (cls == heif_image_input_class_normal ? &lanes[COLOR] : &lanes[ALPHA]));
    assert(cls == heif_image_input_class_normal || cls == heif_image_input_class_alpha);
    assert(x->quality == 77 && x->logging == 2 && x->lossless == 1);
    assert(x->workers == 7 && x->flag == 1 && !strcmp(x->label, "copy"));
    assert(!x->started++);
    if (x == &lanes[ALPHA] && !strcmp(mode, "alpha-start-error"))
        return plugin_failure();
    return heif_error_success;
}
static heif_error frame(void *p, const heif_image *im, uintptr_t nr) {
    lane *x = p;
    assert(im && x->started == 1 && nr == x->submitted && !x->drains);
    assert(heif_image_get_duration(im) == duration(nr));
    if (x == &lanes[ALPHA]) {
        assert(heif_image_get_chroma_format(im) == heif_chroma_monochrome);
        size_t stride = 0;
        const uint8_t *a = heif_image_get_plane_readonly2(im, heif_channel_Y, &stride);
        assert(a && stride >= 64);
        for (int i = 0; i < 64; ++i)
            for (int j = 0; j < 64; ++j)
                assert(a[i * stride + j] == value(3, j, i, nr));
    } else {
        assert(heif_image_get_chroma_format(im) == heif_chroma_420);
        if (strcmp(mode, "implicit")) {
            for (int c = 0; c < 3; ++c) {
                int n = c == 0 ? 64 : 32;
                size_t stride = 0;
                const uint8_t *plane = heif_image_get_plane_readonly2(im, (heif_channel)c, &stride);
                assert(plane && stride >= (size_t)n);
                for (int y = 0; y < n; ++y)
                    for (int x = 0; x < n; ++x)
                        assert(plane[y * stride + x] == value(c, x, y, nr));
            }
        }
    }
    x->submitted++;
    if (x == &lanes[ALPHA] && nr == 1 && !strcmp(mode, "alpha-frame-error"))
        return plugin_failure();
    x->ready = x->submitted > x->delay;
    return heif_error_success;
}
static heif_error end(void *p) {
    lane *x = p;
    assert(x->started && x->submitted == frames() && ++x->drains <= (layered() ? frames() + 2 : 8));
    // The final successful null poll terminates the v4 stream. Simulate
    // either encoder ending one packet early, after all earlier delays.
    if (layered() && x->emitted + 1 == x->submitted &&
        strstr(mode, x == &lanes[COLOR] ? "-short-color" : "-short-alpha")) {
        x->ready = 0;
        return heif_error_success;
    }
    if ((x == &lanes[ALPHA] && !strcmp(mode, "alpha-error")) ||
        (x == &lanes[COLOR] && !strcmp(mode, "color-error")))
        return plugin_failure();
    x->ready = x->submitted > x->emitted && !(x == &lanes[ALPHA] && !strcmp(mode, "alpha-short"));
    return heif_error_success;
}
static heif_error packet(void *p, uint8_t **bytes, int *size, uintptr_t *nr, int *key, int *more) {
    lane *x = p;
    assert(bytes && size && nr);
    if (!x->ready) {
        *bytes = NULL;
        *size = 0;
        return heif_error_success;
    }
    if (!x->part) {
        int count = fgetc(x->input);
        assert(count > 0 && count < 32);
        x->part = (unsigned)count;
    }
    int hi = fgetc(x->input), lo = fgetc(x->input);
    assert(hi >= 0 && lo >= 0);
    *size = hi * 256 + lo;
    assert(*size && fread(x->data, 1, (size_t)*size, x->input) == (size_t)*size);
    *bytes = x->data;
    *nr = x->emitted;
    if (layered()) {
        // Payloads carry a separate display index for every NAL in the
        // access unit. Decode order is intentionally different on each track.
        int display = fgetc(x->input);
        assert(display >= 0 && (unsigned)display < x->submitted);
        *nr = (uintptr_t)display;
    }
    else if (x->reorder && (*nr == 1 || *nr == 2)) *nr = 3 - *nr;
    if (x == &lanes[ALPHA] && !strcmp(mode, "alpha-duplicate") && x->emitted == 2) *nr = 0;
    if (key) *key = !x->reorder || x->emitted == 0;
    if (more) *more = x->part > 1;
    if (!--x->part) { x->ready = 0; x->emitted++; }
    return heif_error_success;
}

static heif_encoder_plugin encoder = {
    .plugin_api_version = 4, .id_name = "independent", .priority = 9999,
    .supports_lossy_compression = 1, .supports_lossless_compression = 1,
    .get_plugin_name = name, .new_encoder = create, .free_encoder = destroy,
    .set_parameter_quality = set_quality, .get_parameter_quality = get_quality,
    .set_parameter_lossless = set_lossless, .get_parameter_lossless = get_lossless,
    .set_parameter_logging_level = set_logging, .get_parameter_logging_level = get_logging,
    .list_parameters = list, .set_parameter_integer = set_int, .get_parameter_integer = get_int,
    .set_parameter_boolean = set_bool, .get_parameter_boolean = get_bool,
    .set_parameter_string = set_string, .get_parameter_string = get_string,
    .query_input_colorspace2 = query, .start_sequence_encoding = start,
    .encode_sequence_frame = frame, .end_sequence_encoding = end, .get_compressed_data2 = packet,
    .does_indicate_keyframes = 1
};

static void encode(heif_context *ctx, const char *file, int hevc) {
    encoder.compression_format = hevc ? heif_compression_HEVC : heif_compression_AV1;
    OK(heif_register_encoder_plugin(&encoder));
    heif_encoder *enc = NULL;
    OK(heif_context_get_encoder_for_format(ctx, encoder.compression_format, &enc));
    assert(!strcmp(heif_encoder_get_name(enc), name()));
    OK(heif_encoder_set_lossy_quality(enc, 77));
    OK(heif_encoder_set_lossless(enc, 1));
    OK(heif_encoder_set_logging_level(enc, 2));
    OK(heif_encoder_set_parameter_integer(enc, "workers", 7));
    OK(heif_encoder_set_parameter_boolean(enc, "flag", 1));
    OK(heif_encoder_set_parameter_string(enc, "label", "copy"));
    lanes[COLOR].reorder = !strncmp(mode, "color-b", 7);
    lanes[ALPHA].reorder = !strncmp(mode, "alpha-b", 7);
    lanes[COLOR].delay = !strcmp(mode, "alpha-late") ? 0 : 2;
    lanes[ALPHA].delay = !strcmp(mode, "color-late") ? 0 : 3;
    if (layered()) {
        int flip = !!strstr(mode, "-flip");
        lanes[COLOR].reorder = lanes[ALPHA].reorder = 1;
        lanes[COLOR].delay = flip ? 3 : 7;
        lanes[ALPHA].delay = flip ? 7 : 3;
    }
    heif_context_set_sequence_timescale(ctx, 1000);
    heif_context_set_number_of_sequence_repetitions(ctx, 2);
    heif_track_options *o = heif_track_options_alloc();
    heif_track_options_set_timescale(o, 1000);
    heif_sequence_encoding_options *so = heif_sequence_encoding_options_alloc();
    so->save_alpha_channel = 1;
    so->gop_structure = lanes[COLOR].reorder || lanes[ALPHA].reorder ?
        heif_sequence_gop_structure_unrestricted : heif_sequence_gop_structure_intra_only;
    heif_track *t = NULL;
    OK(heif_context_add_visual_sequence_track(ctx, 64, 64, heif_track_type_image_sequence, o, so, &t));
    heif_image *im = NULL;
    int implicit = !strcmp(mode, "implicit");
    if (implicit) {
        OK(heif_image_create(64, 64, heif_colorspace_RGB, heif_chroma_interleaved_RGBA, &im));
        OK(heif_image_add_plane(im, heif_channel_interleaved, 64, 64, 8));
    } else {
        OK(heif_image_create(64, 64, heif_colorspace_YCbCr, heif_chroma_420, &im));
        for (int c = 0; c < 4; ++c) {
            int n = c == 1 || c == 2 ? 32 : 64;
            OK(heif_image_add_plane(im, c == 3 ? heif_channel_Alpha : (heif_channel)c, n, n, 8));
        }
    }
    heif_error rc = heif_error_success;
    for (unsigned i = 0; i < frames(); ++i) {
        for (int c = implicit ? 3 : 0; c < 4; ++c) {
            heif_channel ch = c == 3 ? heif_channel_Alpha : (heif_channel)c;
            size_t stride = 0;
            uint8_t *plane = heif_image_get_plane2(im, implicit ? heif_channel_interleaved : ch, &stride);
            int n = c == 1 || c == 2 ? 32 : 64;
            assert(plane && stride >= (size_t)n);
            if (implicit) fill(plane, stride, n, n, 4);
            for (int y = 0; y < n; ++y)
                for (int x = 0; x < n; ++x)
                    plane[y * stride + (implicit ? x * 4 + 3 : x)] = value(c, x, y, i);
        }
        heif_image_set_duration(im, duration(i));
        if ((!i && !strcmp(mode, "alpha-start-error")) || (i == 1 && !strcmp(mode, "alpha-frame-error"))) {
            rc = heif_track_encode_sequence_image(t, im, enc, so);
            assert(rc.code == heif_error_Encoder_plugin_error);
            assert(heif_track_encode_sequence_image(t, im, enc, so).code);
            assert(heif_track_encode_end_of_sequence(t, enc).code);
            assert(lanes[COLOR].submitted == i + 1 && lanes[ALPHA].submitted == (i ? 2 : 0));
            assert(!lanes[COLOR].drains && !lanes[ALPHA].drains);
            break;
        }
        OK(heif_track_encode_sequence_image(t, im, enc, so));
        if (layered() && i < 2) assert(!lanes[COLOR].emitted && !lanes[ALPHA].emitted);
    }
    for (int i = 0; !rc.code && i < N; ++i)
        assert(lanes[i].submitted == frames() && lanes[i].emitted == frames() - lanes[i].delay && !lanes[i].drains);
    heif_image_release(im);
    heif_track_options_release(o);
    heif_sequence_encoding_options_release(so);
    if (implicit) heif_encoder_release(enc);
    else if (!rc.code) rc = heif_track_encode_end_of_sequence(t, enc);
    if (layered() && strstr(mode,"-short-")) {
        heif_error retry = heif_track_encode_end_of_sequence(t, enc);
        heif_error write = heif_context_write_to_file(ctx, file);
        printf("%d/%d,%d/%d,", retry.code, retry.subcode, write.code, write.subcode);
    }
    else if (rc.code) {
        assert(heif_context_write_to_file(ctx, file).code);
    }
    else {
        OK(heif_context_write_to_file(ctx, file));
        if (implicit) OK(heif_context_write_to_file(ctx, file));
    }
    if (!implicit) heif_encoder_release(enc);
    heif_track_release(t);
    heif_context_free(ctx);
    assert(created == N && freed == N);
    for (int i = 0; i < N; ++i)
        printf("%u,%u,%u,", lanes[i].delay, lanes[i].emitted, lanes[i].drains);
    printf("%u,%d/%d\n", freed, rc.code, rc.subcode);
}

static void read_back(heif_context *ctx, const char *file) {
    OK(heif_context_read_from_file(ctx, file, NULL));
    assert(heif_context_number_of_sequence_tracks(ctx) == 2);
    heif_track *t = heif_context_get_track(ctx, 0);
    assert(t && heif_track_has_alpha_channel(t));
    for (unsigned i = 0; i < 8; ++i) {
        heif_image *im = NULL;
        OK(heif_track_decode_next_image(t, &im, heif_colorspace_undefined, heif_chroma_undefined, NULL));
        assert(heif_image_get_duration(im) == duration(i));
        for (int j = 0; j < 4; ++j) {
            size_t stride;
            heif_channel channel = j == 3 ? heif_channel_Alpha : (heif_channel)j;
            const uint8_t *plane = heif_image_get_plane_readonly2(im, channel, &stride);
            int n = j == 1 || j == 2 ? 32 : 64;
            assert(plane && stride >= (size_t)n);
            for (int y = 0; y < n; ++y)
                assert(fwrite(plane + y * stride, 1, n, stdout) == (size_t)n);
        }
        heif_image_release(im);
    }
    heif_image *im = NULL;
    assert(heif_track_decode_next_image(t, &im, heif_colorspace_undefined, heif_chroma_undefined, NULL).code == heif_error_End_of_sequence);
    heif_track_release(t);
    heif_context_free(ctx);
}

int main(int argc, char **argv) {
    assert(argc == 7);
    init(argv[1]);
    mode = argv[2];
    heif_context *ctx = heif_context_alloc();
    if (!strcmp(mode, "read") || !strcmp(mode, "read-cfr")) read_back(ctx, argv[6]);
    else {
        for (int i = 0; i < N; i++) {
            lanes[i].input = fopen(argv[4+i], "rb");
            assert(lanes[i].input);
        }
        encode(ctx, argv[6], !strcmp(argv[3], "heic"));
        for (int i = 0; i < N; i++) fclose(lanes[i].input);
    }
    heif_deinit();
    return 0;
}
