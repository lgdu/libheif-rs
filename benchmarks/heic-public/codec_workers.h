// SPDX-License-Identifier: LGPL-3.0-or-later
// Linux diagnostic DSOs only. Charge CPU consumed by native decoder
// threads to that decoder. Container scheduling and spawning stay visible.
// The workers are joined by the codec before the end marker.
#ifndef HEIF_BENCH_CODEC_WORKERS_H
#define HEIF_BENCH_CODEC_WORKERS_H
#include <dlfcn.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdlib.h>
#include <time.h>

typedef void *(*Run)(void *);
enum { MAX_THREADS = 1024 };
struct worker { Run fn; void *arg; uint64_t cpu; };
static struct worker children[MAX_THREADS];
static atomic_uint started, joined;
static _Thread_local int in_decoder;
static int (*create_thread)(pthread_t *, const pthread_attr_t *, Run, void *);
static pthread_once_t resolved = PTHREAD_ONCE_INIT;

static void resolve(void) {
    create_thread = dlsym(RTLD_NEXT, "pthread_create");
    if (!create_thread) abort();
}

static void *decoder_worker(void *opaque) {
    struct worker *w = opaque;
    in_decoder = 1;
    void *result = w->fn(w->arg);
    struct timespec t;
    if (clock_gettime(CLOCK_THREAD_CPUTIME_ID, &t)) abort();
    w->cpu = (uint64_t)t.tv_sec * 1000000000 + (uint64_t)t.tv_nsec;
    atomic_fetch_add(&joined, 1);
    return result;
}

int pthread_create(pthread_t *id, const pthread_attr_t *attr, Run fn, void *arg) {
    pthread_once(&resolved, resolve);
    if (!in_decoder) return create_thread(id, attr, fn, arg);
    unsigned i = atomic_fetch_add(&started, 1);
    if (i >= MAX_THREADS) abort();
    children[i] = (struct worker){fn, arg, 0};
    return create_thread(id, attr, decoder_worker, &children[i]);
}

static uint64_t decoder_worker_cpu(void) {
    if (started != joined) abort();
    uint64_t total = 0;
    for (unsigned i = 0; i < started; ++i) total += children[i].cpu;
    return total;
}
#endif
