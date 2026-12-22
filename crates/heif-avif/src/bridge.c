// SPDX-License-Identifier: LGPL-3.0-or-later
// Keep dav1d's version-dependent public structs on the C stack. The Rust
// callback finishes before either the picture or borrowed packet is released.
#define _POSIX_C_SOURCE 200809L
#include <dav1d/dav1d.h>
#include <errno.h>
#include <stddef.h>
#include <stdint.h>
#include "timing.h"

typedef struct {
    const uint8_t *planes[3];
    ptrdiff_t stride[2];
    int width, height, depth, layout, chroma_position;
    int primaries, transfer, matrix, full_range;
} Frame;

static void borrowed(const uint8_t *data, void *cookie) {
    (void)data;
    (void)cookie;
}

// Return a layout code independent of dav1d's enum values. The AV1
// sequence flags and the decoded picture must agree before Rust sees rows.
static int picture_layout(const Dav1dPicture *picture) {
    const Dav1dSequenceHeader *seq = picture->seq_hdr;
    if (!seq || !seq->still_picture || seq->layout != picture->p.layout ||
        seq->hbd > 2 || picture->p.bpc != 8 + 2 * seq->hbd ||
        seq->monochrome != (picture->p.layout == DAV1D_PIXEL_LAYOUT_I400)) {
        return 0;
    }
    // dav1d's hbd is 0, 1 or 2 for 8, 10 or 12 bits. Profile 2 covers
    // every 12-bit layout and all 4:2:2 pictures.
    const int twelve_bit = seq->hbd == 2;
    switch (picture->p.layout) {
    case DAV1D_PIXEL_LAYOUT_I400:
        return seq->profile == (twelve_bit ? 2 : 0) && seq->ss_hor && seq->ss_ver ? 400 : 0;
    case DAV1D_PIXEL_LAYOUT_I420:
        return seq->profile == (twelve_bit ? 2 : 0) && seq->ss_hor && seq->ss_ver ? 420 : 0;
    case DAV1D_PIXEL_LAYOUT_I422:
        return seq->profile == 2 && seq->ss_hor && !seq->ss_ver ? 422 : 0;
    case DAV1D_PIXEL_LAYOUT_I444:
        return seq->profile == (twelve_bit ? 2 : 1) && !seq->ss_hor && !seq->ss_ver ? 444 : 0;
    default:
        return 0;
    }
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
    const int layout = picture_layout(&picture);
    if (layout) {
        const Dav1dSequenceHeader *seq = picture.seq_hdr;
        const Frame frame = {
            {picture.data[0], layout == 400 ? NULL : picture.data[1],
             layout == 400 ? NULL : picture.data[2]},
            {picture.stride[0], layout == 400 ? 0 : picture.stride[1]},
            picture.p.w, picture.p.h, picture.p.bpc, layout, seq->chr,
            seq->pri, seq->trc, seq->mtrx, seq->color_range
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
