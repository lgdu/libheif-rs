// SPDX-License-Identifier: LGPL-3.0-or-later
// Compile both the client and the loadable module from the same descriptor.
// No timers. The first worker waits for its peer's last observable event.
#include "../author.h"
#include <libheif/heif_plugin.h>
#include <dlfcn.h>
#include <pthread.h>
#include <stdatomic.h>

struct events {
    pthread_mutex_t lock;
    pthread_cond_t changed;
    atomic_int starts, stops, created, freed, progress, polls, begins, ends, finished[2];
    int fail, limit, stop, reverse, strict, release, guarded, extra;
    const heif_plugin_info *plugin;
    const char *path;
    unsigned char right[65536];
    size_t bytes;
};
extern struct events state;
static int mapped(void) {
    void *m = dlopen(state.path, RTLD_NOLOAD | RTLD_LAZY);
    if (m)
        dlclose(m);
    return m != NULL;
}
static void notify(void) {
    pthread_mutex_lock(&state.lock);
    pthread_cond_broadcast(&state.changed);
    pthread_mutex_unlock(&state.lock);
}
struct session {
    int tile;
    char message[64];
};
static const char *name(void) { return "P25 ordered tiles"; }
static void start(void) { ++state.starts; }
static void stop(void) {
    assert(state.created == state.freed);
    ++state.stops;
}
static int score(heif_compression_format f) {
    return f == heif_compression_HEVC || f == heif_compression_AV1 ? 2000 : 0;
}
static int priority(const heif_decoder_plugin_compressed_format_description *f) {
    return score(f->format);
}
static heif_error create(void **p) {
    *p = calloc(1, sizeof(struct session));
    assert(*p);
    ++state.created;
    return (heif_error){0, 0, "OK"};
}
static heif_error factory(void **p, const heif_decoder_plugin_options *o) {
    assert(o && score(o->format) && !!o->strict_decoding == state.strict);
    return create(p);
}
static void destroy(void *p) {
    int i = ((struct session *)p)->tile;
    memset(p, 0, sizeof(struct session));
    free(p);
    ++state.freed;
    ++state.finished[i];
    notify();
}
static heif_error push(void *p, const void *data, size_t size, uintptr_t token) {
    (void)token;
    if (size >= state.bytes && !memcmp((const unsigned char *)data + size - state.bytes,
                                       state.right, state.bytes))
        ((struct session *)p)->tile = 1;
    return (heif_error){0, 0, "OK"};
}
static void legacy_strict(void *p, int strict) {
    (void)p;
    (void)strict;
    // Version 6 already consumed strictness in new_decoder2.
    abort();
}
static heif_error flush(void *p) {
    assert(p);
    if (state.extra == 3) {
        struct session *s = p;
        strcpy(s->message, "failed flush");
        return (heif_error){7, 100, s->message};
    }
    return (heif_error){0, 0, "OK"};
}
static heif_error decode(void *p, heif_image **out, uintptr_t *token, const heif_security_limits *limits) {
    (void)limits;
    (void)token;
    struct session *s = p;
    int i = s->tile;
    if (!i && state.reverse) {
        // Wait for progress for non-fatal skips so the upstream order of
        // insertion into the warnings vector is also reproducible.
        int fatal = (state.fail & 2) && (state.strict || state.limit == 2);
        pthread_mutex_lock(&state.lock);
        while (fatal ? !state.finished[1] : !state.progress)
            pthread_cond_wait(&state.changed, &state.lock);
        pthread_mutex_unlock(&state.lock);
    }
    if (state.release && i == state.reverse) {
        OK(heif_unload_plugin(state.plugin));
        assert(mapped() && !state.stops);
    }
    if (state.fail & (1 << i)) {
        snprintf(s->message, sizeof s->message, "ordered tile %d", i);
        if (state.limit == i + 1)
            return (heif_error){6, 1000, s->message};
        return (heif_error){7, i ? 101 : 100, s->message};
    }
    OK(heif_image_create(64, 64, heif_colorspace_YCbCr, heif_chroma_420, out));
    for (int c = 0; c < 3; ++c) {
        int n = c ? 32 : 64;
        OK(heif_image_add_plane(*out, (heif_channel)c, n, n, 8));
        size_t stride;
        uint8_t *dst = heif_image_get_plane2(*out, (heif_channel)c, &stride);
        assert(dst && stride >= (size_t)n);
        for (int y = 0; y < n; ++y)
            memset(dst + y * stride, c ? 128 : 64 + i, n);
    }
    if (state.extra == 1 || state.extra == 2 || state.extra == 5)
        heif_image_add_decoding_warning(*out, (heif_error){2, 101, "local warning"});
    return (heif_error){0, 0, "OK"};
}
static heif_decoder_plugin table = {
    .plugin_api_version = 6, .get_plugin_name = name, .id_name = "ordered",
    .init_plugin = start, .deinit_plugin = stop, .does_support_format = score,
    .set_strict_decoding = legacy_strict,
    .new_decoder = create, .free_decoder = destroy, .minimum_required_libheif_version = 0x01170000,
    .does_support_format2 = priority, .new_decoder2 = factory, .push_data2 = push,
    .flush_data = flush, .decode_next_image2 = decode
};

#ifdef MODULE
heif_plugin_info plugin_info = {1, heif_plugin_type_decoder, &table, NULL};
#else
struct events state = {.lock = PTHREAD_MUTEX_INITIALIZER, .changed = PTHREAD_COND_INITIALIZER};
static void begin(heif_progress_step step, int count, void *data) {
    assert(!data && step == heif_progress_step_total && count == 2);
    ++state.begins;
}
static void update(heif_progress_step step, int n, void *data) {
    assert(!data && step == heif_progress_step_total && n >= 0 && n <= 2);
    if (n) {
        assert(++state.progress == n);
        notify();
    } else
        assert(!state.progress);
}
static int cancel(void *data) {
    assert(!data);
    return ++state.polls == state.stop;
}
static void end(heif_progress_step step, void *data) {
    assert(!data && step == heif_progress_step_total);
    ++state.ends;
}
static int inspect(heif_image *im, int missing) {
    assert(im && heif_image_get_primary_width(im) == 128 && heif_image_get_primary_height(im) == 64);
    size_t stride;
    const uint8_t *y = heif_image_get_plane_readonly2(im, heif_channel_Y, &stride);
    assert(y && stride >= 128);
    int blank = 1;
    for (int r = 0; r < 64; r++)
        for (int x = 0; x < 128; x++)
            if (missing & (1 << (x / 64)))
                blank &= !y[r * stride + x];
            else
                assert(y[r * stride + x] == 64 + x / 64);
    return blank;
}
static heif_error warning(heif_image *im) {
    heif_error e = {0};
    if (im) {
        int n = heif_image_get_decoding_warnings(im, 0, NULL, 0);
        assert(n == 0 || n == 1);
        if (n) {
            assert(heif_image_get_decoding_warnings(im, 0, &e, 1) == 1);
            assert(e.code && e.message && *e.message);
        }
    }
    return e;
}
static void clear(void) {
    state.created = state.freed = state.begins = state.ends = 0;
    state.polls = state.progress = state.finished[0] = state.finished[1] = 0;
}
static heif_error attempt(heif_image_handle *h, heif_decoding_options *o, heif_image **out) {
    clear();
    int rgb = state.extra == 2;
    heif_error e = heif_decode_image(h, out, rgb ? heif_colorspace_RGB : heif_colorspace_YCbCr,
                                     rgb ? heif_chroma_interleaved_RGB : heif_chroma_420, o);
    if (!state.created || state.created != state.freed || !e.code != !!*out)
        fprintf(stderr, "ref %d status %d/%d %s decoder %d/%d progress %d\n", state.guarded,
                e.code, e.subcode, e.message, state.created, state.freed, state.progress);
    assert(state.created && state.created == state.freed && !e.code == !!*out);
    return e;
}
int main(int argc, char **argv) {
    assert(argc == 12 || argc == 13);
    state.extra = argc == 13 ? atoi(argv[12]) : 0;
    init(argv[1]);
    FILE *file = fopen(argv[3], "rb");
    assert(file);
    state.bytes = fread(state.right, 1, sizeof state.right, file);
    assert(state.bytes && feof(file));
    fclose(file);
    int threads = atoi(argv[4]);
    state.strict = atoi(argv[5]);
    state.fail = atoi(argv[6]);
    state.limit = atoi(argv[7]);
    state.stop = atoi(argv[8]);
    state.reverse = threads > 0 && state.stop != 1;
    state.path = argv[9];
    state.release = atoi(argv[10]);
    state.guarded = atoi(argv[11]);
    void *guard = NULL;
    if (*state.path) {
        // 1.23.7 keeps the decoder table registered after the module is
        // unloaded. Pin only the reference DSO until heif_deinit().
        if (state.guarded)
            assert((guard = dlopen(state.path, RTLD_NOW)));
        const heif_plugin_info *second = NULL;
        OK(heif_load_plugin(state.path, &state.plugin));
        OK(heif_load_plugin(state.path, &second));
        assert(state.plugin == second && mapped());
        OK(heif_unload_plugin(second));
        assert(mapped());
    } else {
        OK(heif_register_decoder_plugin(&table));
    }
    assert(state.starts == 1 && !state.stops);
    heif_context *ctx = heif_context_alloc();
    heif_context_set_max_decoding_threads(ctx, threads);
    OK(heif_context_read_from_file(ctx, argv[2], NULL));
    heif_image_handle *h = NULL;
    OK(heif_context_get_primary_image_handle(ctx, &h));
    heif_decoding_options *o = heif_decoding_options_alloc();
    o->decoder_id = "ordered";
    o->strict_decoding = state.strict;
    o->num_codec_threads = 1;
    if (!state.extra) {
        o->start_progress = begin;
        o->on_progress = update;
        o->cancel_decoding = cancel;
        o->end_progress = end;
    } else {
        state.reverse = 0;
    }
    heif_image *im = NULL;
    heif_error e = attempt(h, o, &im);
    heif_error w = warning(im);
    int blank = -1;
    if (im && (!state.extra || state.extra >= 4))
        blank = inspect(im, state.fail);
    if (!state.guarded && e.code == 7 && state.extra == 3)
        assert(e.message && strstr(e.message, "failed flush"));
    else if (!state.guarded && e.code == 7)
        assert(e.message && strstr(e.message, e.subcode == 100 ? "ordered tile 0" : "ordered tile 1"));
    printf("%d/%d,%d,%d,%d,%d,%d,%d,%d,%d/%d,%d,", e.code, e.subcode,
           state.polls, state.begins, state.progress, state.ends, state.finished[0], state.finished[1],
           state.freed, w.code, w.subcode, blank);
    if (!state.release && !state.extra) {
        state.stop = state.fail = state.limit = 0;
        state.reverse = threads > 0;
        heif_image *retry = NULL;
        OK(attempt(h, o, &retry));
        assert(inspect(retry, 0) && !warning(retry).code && state.freed == 2 && state.ends == 1);
        heif_image_release(retry);
        if (*state.path)
            OK(heif_unload_plugin(state.plugin));
    }
    if (state.extra && *state.path)
        OK(heif_unload_plugin(state.plugin));
    printf("%d,%d,", state.stops, *state.path ? mapped() : -1);
    heif_decoding_options_free(o);
    heif_image_handle_release(h);
    heif_context_free(ctx);
    heif_deinit();
    heif_error saved = warning(im);
    assert(saved.code == w.code && saved.subcode == w.subcode);
    if (im)
        heif_image_release(im);
    if (guard)
        dlclose(guard);
    printf("%d,%d,%d\n", state.starts, state.stops, *state.path ? mapped() : -1);
}
#endif
