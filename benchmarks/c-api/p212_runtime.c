// SPDX-License-Identifier: LGPL-3.0-or-later
// Build once with the 1.23.7 headers. Each run is a fresh process so the
// registration order and paired heif_init calls start from a known state.
#define _GNU_SOURCE
#include <assert.h>
#include <dlfcn.h>
#include <inttypes.h>
#include <libheif/heif.h>
#include <libheif/heif_plugin.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>

static void require(heif_error rc, int line) {
    if (rc.code) {
        fprintf(stderr, "line %d: %d/%d %s\n", line, rc.code, rc.subcode, rc.message);
        exit(2);
    }
}
#define OK(expr) require((expr), __LINE__)
static int starts, stops, objects, releases;
static void start(void) { ++starts; }
static void stop(void) { ++stops; }
static const char* one(void) { return "p21-first"; }
static const char* two(void) { return "p21-second"; }
static heif_error create(void** p) {
    *p = calloc(1, sizeof(int));
    assert(*p);
    ++objects;
    return heif_error_success;
}
static void release(void* p) {
    ++releases;
    free(p);
}
static heif_error set(void* p, int quality) {
    *(int*)p = quality;
    return heif_error_success;
}

static void plugins(int priority, int reverse, int rust) {
    static heif_encoder_plugin first = {
        .plugin_api_version = 4, .compression_format = heif_compression_AV1,
        .id_name = "p21-first", .get_plugin_name = one, .init_plugin = start,
        .cleanup_plugin = stop, .new_encoder = create, .free_encoder = release,
        .set_parameter_quality = set, .supports_lossy_compression = 1
    };
    static heif_encoder_plugin second;
    first.priority = priority;
    second = first;
    second.id_name = two();
    second.get_plugin_name = two;
    const heif_encoder_plugin* a = reverse ? &second : &first;
    const heif_encoder_plugin* b = reverse ? &first : &second;
    OK(heif_init(NULL));
    OK(heif_register_encoder_plugin(a));
    OK(heif_register_encoder_plugin(b));
    assert(starts == 2);
    const heif_encoder_descriptor* list[8];
    int n = heif_get_encoder_descriptors(heif_compression_AV1, NULL, list, 8);
    assert(n >= 3);
    // The built-in AOM priority is 60 in encoder_aom.cc (not 100 like the decoder).
    for (int i = 0; i < 3; ++i) {
        const char* expected[] = {"aom", a->id_name, b->id_name};
        const char* id = heif_encoder_descriptor_get_id_name(list[i]);
        assert(!strcmp(id, expected[(i + (priority > 60)) % 3]));
    }
    heif_encoder* selected = NULL;
    OK(heif_context_get_encoder_for_format(NULL, heif_compression_AV1, &selected));
    assert(!strcmp(heif_encoder_get_name(selected), heif_encoder_descriptor_get_name(list[0])));
    heif_encoder_release(selected);
    heif_encoder* sessions[2] = {NULL, NULL};
    for (int i = 0; i < 2; ++i) {
        const char* id = i ? two() : one();
        const heif_encoder_descriptor* desc = NULL;
        assert(heif_get_encoder_descriptors(heif_compression_AV1, id, &desc, 1) == 1);
        OK(heif_context_get_encoder(NULL, desc, &sessions[i]));
        assert(!strcmp(heif_encoder_get_name(sessions[i]), id));
    }
    heif_deinit();
    assert(stops == 0);
    heif_deinit();
    // Upstream unregisters static tables at final deinit. Rust preserves the
    // hooks until the last live session. No callback requires global state here.
    assert(stops == (rust ? 0 : 2));
    OK(heif_init(NULL));
    assert(heif_get_version_number() == 0x01170700);
    assert(!heif_get_encoder_descriptors(heif_compression_AV1, one(), NULL, 0));
    assert(!heif_get_encoder_descriptors(heif_compression_AV1, two(), NULL, 0));
    for (int i = 0; i < 2; ++i) {
        OK(heif_encoder_set_lossy_quality(sessions[i], 43));
        heif_encoder_release(sessions[i]);
        assert(stops == (rust ? i + 1 : 2));
    }
    assert(starts == stops && objects == releases && objects == 2 + (priority > 60));
    printf("plugin-%d-%d,,,%d,%d,%d,%d,,\n", priority, reverse, starts, stops, objects, releases);
}

static uint8_t* read_file(const char* path, size_t* size) {
    FILE* f = fopen(path, "rb");
    assert(f && !fseek(f, 0, SEEK_END) && ftell(f) > 0);
    *size = ftell(f);
    rewind(f);
    uint8_t* data = malloc(*size);
    assert(data && fread(data, 1, *size, f) == *size && !fclose(f));
    return data;
}

static uint64_t rgba(const heif_image* im) {
    int w = heif_image_get_primary_width(im), h = heif_image_get_primary_height(im);
    size_t stride;
    const uint8_t* p = heif_image_get_plane_readonly2(im, heif_channel_interleaved, &stride);
    assert(w > 0 && h > 0 && p && stride >= (size_t)w * 4);
    uint64_t hash = UINT64_C(14695981039346656037);
    for (int y = 0; y < h; ++y)
        for (int x = 0; x < w * 4; ++x)
            hash = (hash ^ p[y*stride+x]) * UINT64_C(1099511628211);
    return hash;
}

static heif_image* decode(heif_image_handle* h) {
    heif_image* out = NULL;
    OK(heif_decode_image(h, &out, heif_colorspace_RGB, heif_chroma_interleaved_RGBA, NULL));
    return out;
}

static heif_image* reread(const char* borrowed, const char* copied, int rust) {
    size_t n1, n2;
    uint8_t* a = read_file(borrowed, &n1);
    uint8_t* b = read_file(copied, &n2);
    heif_context* ctx = heif_context_alloc();
    heif_image_handle *first = NULL, *second = NULL, *current = NULL;
    OK(heif_context_read_from_memory_without_copy(ctx, a, n1, NULL));
    OK(heif_context_get_primary_image_handle(ctx, &first));
    heif_image* old = decode(first);
    OK(heif_context_read_from_memory(ctx, b, n2, NULL));
    memset(b, 0, n2);
    OK(heif_context_get_primary_image_handle(ctx, &second));
    heif_image* picture = decode(second);
    // Partial headers from a valid image fail before the first box is
    // interpreted. Compare both paths, including the 31-byte boundary.
    for (size_t n = 0; n < 32; ++n) {
        heif_error short_copy = heif_context_read_from_memory(ctx, a, n, NULL);
        heif_error short_borrow = heif_context_read_from_memory_without_copy(ctx, a, n, NULL);
        assert(short_copy.code == 2 && !short_copy.subcode);
        assert(short_borrow.code == 2 && !short_borrow.subcode);
    }
    heif_error bad = heif_context_read_from_memory(ctx, b, 3, NULL);
    assert(bad.code == 2 && !bad.subcode);
    OK(heif_context_get_primary_image_handle(ctx, &current));
    heif_context_free(ctx);
    assert(heif_image_handle_get_width(first) == 512);
    assert(heif_image_handle_get_width(second) == 64);
    assert(heif_image_handle_get_width(current) == 64);
    if (rust) {
        // Upstream replaces the file inside the same context before parsing.
        // Only Rust promises a complete independent snapshot after failed reads.
        heif_image_handle* saved[] = {first, second, current};
        for (int i = 0; i < 3; ++i) {
            heif_image* again = decode(saved[i]);
            assert(rgba(again) == rgba(i ? picture : old));
            heif_image_release(again);
        }
    }
    heif_image_handle_release(first);
    heif_image_handle_release(second);
    heif_image_handle_release(current);
    free(a);
    free(b);
    printf("reread,%d,%d,,,,,%016" PRIx64 ",%016" PRIx64 "\n",
           bad.code, bad.subcode, rgba(old), rgba(picture));
    heif_image_release(old);
    return picture;
}

// Author a 6x2 grid. The last 1x1 YUVA input needs four temporary planes.
// Hold a decoded RGBA area on the writer's account to exercise a shared cap.
static heif_image* tile(int w, int h) {
    heif_image* im = NULL;
    OK(heif_image_create(w, h, heif_colorspace_YCbCr, heif_chroma_444, &im));
    const heif_channel planes[] = {heif_channel_Y, heif_channel_Cb, heif_channel_Cr, heif_channel_Alpha};
    for (int i = 0; i < 4; ++i) {
        size_t stride = 0;
        OK(heif_image_add_plane(im, planes[i], w, h, 8));
        uint8_t* p = heif_image_get_plane2(im, planes[i], &stride);
        assert(p && stride >= (size_t)w);
        for (int y = 0; y < h; ++y) memset(p+y*stride, i == 3 ? 192 : 128, w);
    }
    return im;
}

static void author(const char* out, heif_image* decoded, heif_compression_format codec) {
    heif_context* ctx = heif_context_alloc();
    heif_image_handle* h = NULL;
    heif_encoder* enc = NULL;
    OK(heif_context_get_encoder_for_format(ctx, codec, &enc));
    OK(heif_encoder_set_lossless(enc, 1));
    OK(heif_encoder_set_parameter_string(enc, "chroma", "444"));
    if (codec == heif_compression_AV1) {
        OK(heif_encoder_set_parameter_integer(enc, "threads", 1));
    } else {
        OK(heif_encoder_set_parameter(enc, "x265:pools", "none"));
        OK(heif_encoder_set_parameter(enc, "x265:frame-threads", "1"));
    }
    OK(heif_context_add_grid_image(ctx, 321, 65, 6, 2, NULL, &h));
    heif_security_limits* limits = heif_context_get_security_limits(ctx);
    for (int i = 0; i < 12; ++i) {
        int x = i % 6, y = i / 6;
        heif_image* im = tile(x == 5 ? 1 : 64, y ? 1 : 64);
        if (i == 11) {
            heif_image* hold = NULL;
            const uint64_t rgba_bytes = 64 * 64 * 4 + 15, scratch = 4 * (64 * 64 + 15);
            OK(heif_image_extract_area(decoded, 0, 0, 64, 64, limits, &hold));
            assert(rgba(hold) == rgba(decoded));
            limits->max_total_memory = rgba_bytes + scratch - 1;
            for (int trial = 0; trial < 2; ++trial) {
                heif_error bad = heif_context_add_image_tile(ctx, h, x, y, im, enc);
                assert(bad.code == 6 && bad.subcode == 1000);
                assert(heif_image_get_width(im, heif_channel_Alpha) == 1);
                assert(!heif_context_get_number_of_top_level_images(ctx));
            }
            heif_image_release(hold);
            limits->max_total_memory = scratch;
        }
        OK(heif_context_add_image_tile(ctx, h, x, y, im, enc));
        heif_image_release(im);
    }
    OK(heif_context_write_to_file(ctx, out));
    heif_image_handle_release(h);
    heif_encoder_release(enc);
    heif_context_free(ctx);
}

struct progress {
    pthread_mutex_t mutex;
    int starts, ends, count, polls, cancel_on;
};
static void begin(heif_progress_step step, int total, void* data) {
    struct progress* s = data;
    assert(step == heif_progress_step_total && total == 12);
    pthread_mutex_lock(&s->mutex);
    assert(s->starts == s->ends);
    ++s->starts;
    s->count = -1;
    pthread_mutex_unlock(&s->mutex);
}
static void advance(heif_progress_step step, int value, void* data) {
    struct progress* s = data;
    assert(step == heif_progress_step_total);
    pthread_mutex_lock(&s->mutex);
    assert(s->starts == s->ends + 1 && value == ++s->count);
    pthread_mutex_unlock(&s->mutex);
}
static int cancel(void* data) {
    struct progress* s = data;
    pthread_mutex_lock(&s->mutex);
    ++s->polls;
    int stop = s->starts == s->cancel_on && s->count > 0;
    pthread_mutex_unlock(&s->mutex);
    return stop;
}
static void end(heif_progress_step step, void* data) {
    struct progress* s = data;
    assert(step == heif_progress_step_total);
    pthread_mutex_lock(&s->mutex);
    ++s->ends;
    assert(s->starts == s->ends && s->count > 0);
    pthread_mutex_unlock(&s->mutex);
}
static void replay(const char* input, const char* codec, int workers) {
    heif_context* ctx = heif_context_alloc();
    heif_context_set_max_decoding_threads(ctx, workers);
    OK(heif_context_read_from_file(ctx, input, NULL));
    heif_image_handle* h = NULL;
    OK(heif_context_get_primary_image_handle(ctx, &h));
    heif_context_free(ctx);
    heif_decoding_options* o = heif_decoding_options_alloc();
    o->num_codec_threads = 1;
    o->start_progress = begin;
    o->on_progress = advance;
    o->end_progress = end;
    o->cancel_decoding = cancel;
    // Cancel during the first real grid, then arm a hypothetical second
    // grid callback. Per-tile masks are not an independent grid. Finally
    // replay with cancellation disabled, using the same retained handle.
    for (int phase = 1; phase <= 3; ++phase) {
        struct progress s = {.mutex = PTHREAD_MUTEX_INITIALIZER, .cancel_on = phase == 3 ? 0 : phase};
        o->progress_user_data = &s;
        heif_image* output = NULL;
        heif_error rc = heif_decode_image(h, &output, heif_colorspace_RGB,
                                         heif_chroma_interleaved_RGBA, o);
        assert(s.starts == s.ends && s.ends == 1);
        // Parallel dispatch can admit more than one child before the first
        // callback. Drain the admitted set without publishing a partial image.
        assert(s.polls == s.count);
        if (phase == 1) {
            assert(rc.code == 12 && !rc.subcode && !output && s.count >= 2 &&
                   s.count <= (workers ? workers + 1 : 2));
        } else {
            OK(rc);
            assert(output && s.count == 12 && heif_image_has_channel(output, heif_channel_interleaved));
        }
        printf("%s-grid-%d-%d,%d,%d,%d,%d,,,,%016" PRIx64 "\n",
               codec, workers, phase, rc.code, rc.subcode, s.starts, s.ends, output ? rgba(output) : 0);
        if (output) heif_image_release(output);
        assert(!pthread_mutex_destroy(&s.mutex));
    }
    heif_decoding_options_free(o);
    heif_image_handle_release(h);
}

int main(int argc, char** argv) {
    assert(argc >= 4);
    Dl_info info;
    struct stat actual, expected;
    assert(dladdr((void*)heif_decode_image, &info) && info.dli_fname);
    assert(!stat(info.dli_fname, &actual) && !stat(argv[1], &expected));
    assert(actual.st_dev == expected.st_dev && actual.st_ino == expected.st_ino);
    OK(heif_init(NULL));
    int rust = atoi(argv[2]);
    if (!strcmp(argv[3], "plugins")) {
        assert(argc == 6);
        plugins(atoi(argv[4]), atoi(argv[5]), rust);
    } else if (!strcmp(argv[3], "grid")) {
        assert(argc == 6);
        replay(argv[4], argv[5], 0);
        replay(argv[4], argv[5], 1);
        replay(argv[4], argv[5], 4);
    } else {
        assert(argc == 6 || (rust && argc == 8));
        heif_image* picture = reread(argv[4], argv[5], rust);
        if (argc == 8) {
            author(argv[6], picture, heif_compression_AV1);
            author(argv[7], picture, heif_compression_HEVC);
        }
        heif_image_release(picture);
    }
    heif_deinit();
}
