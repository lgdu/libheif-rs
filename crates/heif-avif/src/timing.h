// SPDX-License-Identifier: LGPL-3.0-or-later
#pragma once
#include <stdint.h>
#ifdef HEIF_BENCH
#include <time.h>
#endif

typedef struct {
    uint64_t ns, calls;
} Timing;

#ifdef HEIF_BENCH
static uint64_t now(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000000000ULL + ts.tv_nsec;
}
// Only exclude calls into the codec DSO. Dispatch, checks and the Rust
// callback all belong to self time.
#define NATIVE(call) do {                     \
    uint64_t start = timing ? now() : 0;       \
    call;                                      \
    if (timing) {                              \
        timing->ns += now() - start;           \
        timing->calls++;                       \
    }                                          \
} while (0)
#else
#define NATIVE(call) do { call; } while (0)
#endif
