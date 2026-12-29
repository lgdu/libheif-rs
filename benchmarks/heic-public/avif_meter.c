// SPDX-License-Identifier: LGPL-3.0-or-later
// Diagnostic link only. Both front ends wrap exactly the dav1d ABI calls
// made by their own objects. The installed dav1d DSO is unchanged.
#ifdef HEIF_AVIF_LAYERS
#define _GNU_SOURCE
#include "codec_workers.h"
#else
#define _POSIX_C_SOURCE 200809L
#endif
#include <dav1d/dav1d.h>
#include <inttypes.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

enum { CAP = 256 };
struct stamp { uint64_t wall, thread; };
struct span { uint64_t start, end, cpu; int sign; };
struct point { uint64_t wall; int change; };
struct packet { void (*release)(const uint8_t *, void *); void *cookie; };
static struct span events[CAP];
static struct packet packets[CAP];
static Dav1dPicAllocator allocators[CAP], standard;
static atomic_uint used, opened, wrapped, pictures;
static int threads[CAP];
static uint64_t process_start;
static struct stamp begin;
static int measuring;

// Compiled into an executable handling one decode in one process, with all
// codec contexts closed or idle before the end marker. Only the initiating
// thread starts or stops a run, outside the lifetime of the grid workers.
static uint64_t ns(clockid_t clock) {
    struct timespec ts;
    if (clock_gettime(clock, &ts) != 0) abort();
    return UINT64_C(1000000000) * (uint64_t)ts.tv_sec + (uint64_t)ts.tv_nsec;
}

static struct stamp start(void) {
    struct stamp s;
    s.thread = ns(CLOCK_THREAD_CPUTIME_ID);
    s.wall = ns(CLOCK_MONOTONIC);
    return s;
}

static unsigned slot(atomic_uint *counter) {
    unsigned i = atomic_fetch_add_explicit(counter, 1, memory_order_relaxed);
    if (i >= CAP) abort();
    return i;
}

static void record(struct stamp s, int sign) {
    uint64_t wall = ns(CLOCK_MONOTONIC);
    uint64_t cpu = ns(CLOCK_THREAD_CPUTIME_ID);
    if (measuring)
        events[slot(&used)] = (struct span){s.wall, wall, cpu - s.thread, sign};
}

// The timer instructions around a callback remain charged to the adapter.
// The supplied memory, allocator and release functions are unchanged.
static int allocate(Dav1dPicture *p, void *opaque) {
    Dav1dPicAllocator *a = opaque;
    struct stamp s = start();
    int rc = a->alloc_picture_callback(p, a->cookie);
    record(s, -1);
    return rc;
}
static void release(Dav1dPicture *p, void *opaque) {
    Dav1dPicAllocator *a = opaque;
    struct stamp s = start();
    a->release_picture_callback(p, a->cookie);
    record(s, -1);
}
static void drop_packet(const uint8_t *data, void *opaque) {
    struct packet *p = opaque;
    struct stamp s = start();
    p->release(data, p->cookie);
    record(s, -1);
}

// --wrap is applied only when linking the two benchmark binaries. Calls
// made internally by the shared codec are not wrapped a second time.
#define DECLARE(api) extern __typeof__(dav1d_##api) __real_dav1d_##api
DECLARE(default_settings);
DECLARE(open);
DECLARE(data_wrap);
DECLARE(get_picture);

void __wrap_dav1d_default_settings(Dav1dSettings *s) {
    struct stamp t = start();
    __real_dav1d_default_settings(s);
    record(t, 1);
}
int __wrap_dav1d_open(Dav1dContext **ctx, const Dav1dSettings *settings) {
    unsigned i = slot(&opened);
    threads[i] = settings->n_threads;
    Dav1dSettings config = *settings;
    if (config.allocator.alloc_picture_callback != standard.alloc_picture_callback) {
        allocators[i] = config.allocator;
        config.allocator = (Dav1dPicAllocator){&allocators[i], allocate, release};
    }
    // dav1d creates its task pool when opening a decoder. Distinguish
    // those threads from grid jobs started by the adapter.
#ifdef HEIF_AVIF_LAYERS
    in_decoder = 1;
#endif
    struct stamp t = start();
    int rc = __real_dav1d_open(ctx, &config);
    record(t, 1);
#ifdef HEIF_AVIF_LAYERS
    in_decoder = 0;
#endif
    return rc;
}
int __wrap_dav1d_data_wrap(Dav1dData *data, const uint8_t *buf, size_t sz,
                           void (*callback)(const uint8_t *, void *), void *cookie) {
    struct packet *p = &packets[slot(&wrapped)];
    *p = (struct packet){callback, cookie};
    struct stamp t = start();
    int rc = __real_dav1d_data_wrap(data, buf, sz, callback ? drop_packet : NULL, p);
    record(t, 1);
    return rc;
}
int __wrap_dav1d_get_picture(Dav1dContext *ctx, Dav1dPicture *pic) {
    struct stamp t = start();
    int rc = __real_dav1d_get_picture(ctx, pic);
    record(t, 1);
    if (rc == 0) slot(&pictures);
    return rc;
}
#define VALUE(api, kind, signature, args) \
    DECLARE(api); \
    kind __wrap_dav1d_##api signature { \
        struct stamp t = start(); \
        kind rc = __real_dav1d_##api args; \
        record(t, 1); \
        return rc; \
    }
#define DROP(api, kind) \
    DECLARE(api); \
    void __wrap_dav1d_##api(kind x) { \
        struct stamp t = start(); \
        __real_dav1d_##api(x); \
        record(t, 1); \
    }
VALUE(parse_sequence_header, int, (Dav1dSequenceHeader *h, const uint8_t *p, size_t n), (h, p, n))
VALUE(data_create, uint8_t *, (Dav1dData *d, size_t n), (d, n))
VALUE(send_data, int, (Dav1dContext *c, Dav1dData *d), (c, d))
DROP(picture_unref, Dav1dPicture *)
DROP(data_unref, Dav1dData *)
DROP(close, Dav1dContext **)
#ifdef HEIF_DYNAMIC_CLIENT
// The full C ABI exports version queries and sequence decode as well.
VALUE(version, const char *, (void), ())
DROP(flush, Dav1dContext *)
#endif

void avif_meter_begin(void) {
#ifdef HEIF_AVIF_LAYERS
    pthread_once(&resolved, resolve);
#endif
    Dav1dSettings config;
    __real_dav1d_default_settings(&config);
    standard = config.allocator;
    memset(events, 0, sizeof(events));
    measuring = 1;
    process_start = ns(CLOCK_PROCESS_CPUTIME_ID);
    begin = start();
}

static int compare(const void *pa, const void *pb) {
    const struct point *a = pa, *b = pb;
    return (a->wall > b->wall) - (a->wall < b->wall);
}

void avif_meter_finish(void) {
    uint64_t end = ns(CLOCK_MONOTONIC);
    uint64_t caller = ns(CLOCK_THREAD_CPUTIME_ID) - begin.thread;
    uint64_t process = ns(CLOCK_PROCESS_CPUTIME_ID) - process_start;
    measuring = 0;
    unsigned count = used, contexts = opened, calls = 0;
    if (!contexts || !count || threads[0] <= 0 || contexts != pictures) abort();
#ifdef HEIF_AVIF_LAYERS
    int maximum = 1;
    unsigned pools = 0;
    for (unsigned i = 0; i < contexts; ++i) {
        if (threads[i] <= 0) abort();
        if (threads[i] > maximum) maximum = threads[i];
        if (threads[i] > 1) ++pools;
    }
    uint64_t worker = decoder_worker_cpu();
    if (!!pools != !!started || started < pools) abort();
#else
    for (unsigned i = 1; i < contexts; ++i)
        if (threads[i] != threads[0] || threads[i] != 1) abort();
#endif
    struct point edges[2 * CAP];
    int64_t cpu = 0, sum = 0;
    for (unsigned i = 0; i < count; ++i) {
        struct span e = events[i];
        if (e.start < begin.wall || e.end > end || e.start > e.end) abort();
        edges[2*i] = (struct point){e.start, e.sign};
        edges[2*i+1] = (struct point){e.end, -e.sign};
        sum += e.sign * (int64_t)(e.end - e.start);
        cpu += e.sign * (int64_t)e.cpu;
        calls += e.sign == 1;
    }
    qsort(edges, 2 * count, sizeof(*edges), compare);
    int depth = 0;
    uint64_t busy = 0, last = begin.wall;
    for (unsigned i = 0; i < 2 * count; ++i) {
        if (depth < 0 && edges[i].wall != last) abort();
        if (depth > 0) busy += edges[i].wall - last;
        depth += edges[i].change;
        last = edges[i].wall;
    }
    if (depth || cpu <= 0 || sum < (int64_t)busy || !busy) abort();
#ifdef HEIF_AVIF_LAYERS
    fprintf(stderr, "AVIF_LAYERS %" PRIu64 " %" PRIu64 " %" PRIu64 " %" PRId64
            " %" PRIu64 " %" PRId64 " %u %u %u %d %u %u %" PRIu64 "\n",
            end-begin.wall, process, caller, sum, busy, cpu, calls, count-calls,
            contexts, maximum, pools, started, worker);
#else
    fprintf(stderr, "AVIF_SELF %" PRIu64 " %" PRIu64 " %" PRIu64 " %" PRId64
            " %" PRIu64 " %" PRId64 " %u %u %u %d\n", end-begin.wall, process,
            caller, sum, busy, cpu, calls, count-calls, contexts, threads[0]);
#endif
}
