// SPDX-License-Identifier: LGPL-3.0-or-later
// Diagnostic workers only. Link adapter references through --wrap. The two
// unmodified decoder DSOs keep their original calls, memory and threading.
#define _GNU_SOURCE
#include "codec_workers.h"
#include <inttypes.h>
#include <libde265/de265.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>

#define ENSURE(condition) do { if (!(condition)) { \
    fprintf(stderr, "HEIC measurement failed at %d: %s\n", __LINE__, #condition); abort(); \
} } while (0)

typedef uint64_t ns;
typedef de265_decoder_context *Context;
typedef const de265_image *Image;
enum { MAX_CALLS = 32768 };
struct sample { ns start, end, cpu; };
static struct sample spans[MAX_CALLS], outer;
static atomic_uint used, opened, freed, pushes, planes, requested;
static int measuring;
static ns process_start;

static ns clock_ns(clockid_t clock) {
    struct timespec t;
    if (clock_gettime(clock, &t)) abort();
    return (ns)t.tv_sec * 1000000000 + (ns)t.tv_nsec;
}

static struct sample enter(void) {
    if (!measuring) return (struct sample){0};
    ENSURE(!in_decoder);
    in_decoder = 1;
    ns wall = clock_ns(CLOCK_MONOTONIC);
    return (struct sample){wall, 0, clock_ns(CLOCK_THREAD_CPUTIME_ID)};
}

static void leave(struct sample s) {
    if (!s.start) return;
    s.cpu = clock_ns(CLOCK_THREAD_CPUTIME_ID) - s.cpu;
    s.end = clock_ns(CLOCK_MONOTONIC);
    in_decoder = 0;
    unsigned i = atomic_fetch_add_explicit(&used, 1, memory_order_relaxed);
    if (i >= MAX_CALLS) abort();
    spans[i] = s;
}

#define RECORD(api, type, signature, args, count) \
    type __wrap_de265_##api signature { \
        struct sample s = enter(); \
        type result = de265_##api args; \
        leave(s); \
        if (s.start) { count; } \
        return result; \
    }
#define CALL(api, type, signature, args) RECORD(api, type, signature, args, (void)0)
RECORD(new_decoder, Context, (void), (), ++opened)
RECORD(free_decoder, de265_error, (Context c), (c), ++freed)
RECORD(start_worker_threads, de265_error, (Context c, int n), (c, n), requested += n)
RECORD(push_NAL, de265_error, (Context c, const void *p, int len, de265_PTS pts, void *u),
       (c, p, len, pts, u), ++pushes)
RECORD(get_image_plane, const uint8_t *, (Image p, int ch, int *stride), (p, ch, stride), ++planes)
CALL(decode, de265_error, (Context c, int *more), (c, more))
CALL(flush_data, de265_error, (Context c), (c))
CALL(get_warning, de265_error, (Context c), (c))
CALL(get_security_limits, de265_security_limits *, (Context c), (c))
CALL(get_next_picture, Image, (Context c), (c))
CALL(peek_next_picture, Image, (Context c), (c))
CALL(get_image_height, int, (Image p, int ch), (p, ch))
CALL(get_image_width, int, (Image p, int ch), (p, ch))
CALL(get_bits_per_pixel, int, (Image p, int ch), (p, ch))
CALL(get_chroma_format, de265_chroma, (Image p), (p))
CALL(get_image_colour_primaries, int, (Image p), (p))
CALL(get_image_transfer_characteristics, int, (Image p), (p))
CALL(get_image_full_range_flag, int, (Image p), (p))
CALL(get_image_matrix_coefficients, int, (Image p), (p))
CALL(get_image_PTS, de265_PTS, (Image p), (p))
CALL(get_image_user_data, void *, (Image p), (p))
CALL(get_version, const char *, (void), ())
CALL(isOK, int, (de265_error e), (e))
CALL(get_error_text, const char *, (de265_error e), (e))
CALL(init, de265_error, (void), ())
CALL(free, de265_error, (void), ())

void __wrap_de265_release_next_picture(Context c) {
    struct sample s = enter();
    de265_release_next_picture(c);
    leave(s);
}

static int compare(const void *a, const void *b) {
    ns x = ((const struct sample *)a)->start, y = ((const struct sample *)b)->start;
    return (x > y) - (x < y);
}

void heic_meter_begin(void) {
    pthread_once(&resolved, resolve);
    if (measuring || used) abort();
    // Avoid charging page faults in this diagnostic buffer to either adapter.
    for (unsigned i = 0; i < MAX_CALLS; i += 64) spans[i].start = 1;
    measuring = 1;
    process_start = clock_ns(CLOCK_PROCESS_CPUTIME_ID);
    outer.cpu = clock_ns(CLOCK_THREAD_CPUTIME_ID);
    outer.start = clock_ns(CLOCK_MONOTONIC);
}

void heic_meter_finish(void) {
    outer.end = clock_ns(CLOCK_MONOTONIC);
    ns caller = clock_ns(CLOCK_THREAD_CPUTIME_ID) - outer.cpu;
    ns process = clock_ns(CLOCK_PROCESS_CPUTIME_ID) - process_start;
    measuring = 0;
    ENSURE(opened && opened == freed);
    ENSURE(pushes && planes);
    ns last = outer.start, total = 0, busy = 0, cpu = 0, worker = decoder_worker_cpu();
    qsort(spans, used, sizeof(spans[0]), compare);
    for (unsigned i = 0; i < used; ++i) {
        struct sample s = spans[i];
        ENSURE(s.start >= outer.start && s.end <= outer.end && s.start <= s.end);
        cpu += s.cpu;
        total += s.end - s.start;
        if (s.end > last) {
            busy += s.end - (s.start > last ? s.start : last);
            last = s.end;
        }
    }
    fprintf(stderr, "HEIC_SELF %" PRIu64 " %" PRIu64 " %" PRIu64 " %" PRIu64
            " %" PRIu64 " %" PRIu64 " %" PRIu64 " %u %u %u %u %u %u\n",
            outer.end - outer.start, process, caller, total, busy, cpu, worker, used,
            opened, requested, started, pushes, planes);
}
