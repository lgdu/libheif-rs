// SPDX-License-Identifier: LGPL-3.0-or-later
// Keep dav1d's version-dependent public structs on the C stack. The Rust
// callback finishes before either the picture or borrowed packet is released.
#define _POSIX_C_SOURCE 200809L
#include <dav1d/dav1d.h>
#include <errno.h>
#include <stddef.h>
#include <stdint.h>
#ifdef HEIF_BENCH
#include <time.h>
#endif

typedef struct {
    const uint8_t *planes[3];
    ptrdiff_t stride[2];
    int width, height, primaries, transfer, matrix, full_range;
} Frame;

typedef struct {
    uint64_t ns, calls;
} Timing;

#ifdef HEIF_BENCH
static uint64_t now(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000000000ULL + ts.tv_nsec;
}
// Only exclude calls into the dav1d DSO. Dispatch, checks and the Rust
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

static void borrowed(const uint8_t *data, void *cookie) {
    (void)data;
    (void)cookie;
}

int heif_rs_frame(const uint8_t *bytes, size_t size, int threads, unsigned limit,
                  void (*visit)(void *, const Frame *), void *state, Timing *timing) {
    (void)timing;
    Dav1dSettings settings;
    Dav1dContext *ctx = NULL;
    Dav1dData packet = {0};
    Dav1dPicture picture = {0};
    int status;
    NATIVE(dav1d_default_settings(&settings));
    settings.n_threads = threads;
    settings.all_layers = 0;
    settings.frame_size_limit = limit;
    NATIVE(status = dav1d_open(&ctx, &settings));
    if (status < 0) return -1;
    NATIVE(status = dav1d_data_wrap(&packet, bytes, size, borrowed, NULL));
    if (status < 0) goto close;
    // One complete still-picture packet is submitted to a fresh decoder.
    NATIVE(status = dav1d_send_data(ctx, &packet));
    if (status < 0) {
        NATIVE(dav1d_data_unref(&packet));
        goto close;
    }
    NATIVE(status = dav1d_get_picture(ctx, &picture));
    // A threaded decoder may keep the only frame buffered until EOF.
    if (status == DAV1D_ERR(EAGAIN)) {
        NATIVE(status = dav1d_get_picture(ctx, &picture));
    }
    if (status < 0) goto close;
    const Dav1dSequenceHeader *seq = picture.seq_hdr;
    if (seq && seq->still_picture && picture.p.bpc == 8 &&
        picture.p.layout == DAV1D_PIXEL_LAYOUT_I420) {
        const Frame frame = {
            {picture.data[0], picture.data[1], picture.data[2]},
            {picture.stride[0], picture.stride[1]},
            picture.p.w, picture.p.h, seq->pri, seq->trc, seq->mtrx, seq->color_range
        };
        visit(state, &frame);
    } else {
        status = 1;
    }
    NATIVE(dav1d_picture_unref(&picture));
close:
    NATIVE(dav1d_close(&ctx));
    return status;
}
