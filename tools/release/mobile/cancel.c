// SPDX-License-Identifier: LGPL-3.0-or-later
// Interrupt a real Grid decode at a tile boundary, then reuse all three
// objects (context, image handle and options) for a complete RGBA retry.
#include <libheif/heif.h>
#include <assert.h>
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>

struct state {
    int stop, polls, completed;
};

static int cancel(void *user) {
    struct state *s = user;
    ++s->polls;
    return s->stop && s->completed >= s->stop;
}
static void progress(heif_progress_step step, int count, void *user) {
    assert(step == heif_progress_step_total);
    ((struct state *)user)->completed = count;
}
static void check(heif_error err) {
    if (err.code) {
        fprintf(stderr, "%d/%d %s\n", err.code, err.subcode, err.message);
        exit(1);
    }
}
#ifdef HEIF_EMBED_PROBE
#include "ios/GridProbe.h"
#endif

int heif_probe_cancel(const char *path) {
    check(heif_init(NULL));
    heif_context *ctx = heif_context_alloc();
    heif_decoding_options *o = heif_decoding_options_alloc();
    assert(ctx && o);
    // A single grid worker guarantees callback order and lets us confirm
    // that work began and later tiles did not run.
    heif_context_set_max_decoding_threads(ctx, 0);
    check(heif_context_read_from_file(ctx, path, NULL));
    heif_image_handle *h = NULL;
    check(heif_context_get_primary_image_handle(ctx, &h));
    heif_image *image = NULL;
    struct state interrupted = {2, 0, 0};
    o->progress_user_data = &interrupted;
    o->on_progress = progress;
    o->cancel_decoding = cancel;
    o->num_codec_threads = 1;
    heif_error err = heif_decode_image(h, &image, heif_colorspace_RGB, heif_chroma_interleaved_RGBA, o);
    fprintf(stderr, "cut=%d/%d tiles=%d polls=%d\n", err.code, err.subcode, interrupted.completed,
            interrupted.polls);
    assert(err.code == heif_error_Canceled && !image && interrupted.polls >= 2 &&
           interrupted.completed >= 2);
    struct state retry = {0, 0, 0};
    o->progress_user_data = &retry;
    check(heif_decode_image(h, &image, heif_colorspace_RGB, heif_chroma_interleaved_RGBA, o));
    assert(image && retry.completed > interrupted.completed && retry.polls > interrupted.polls);
    int w = heif_image_get_primary_width(image), height = heif_image_get_primary_height(image),
        stride = 0;
    const uint8_t *rgba = heif_image_get_plane_readonly(image, heif_channel_interleaved, &stride);
    assert(w == 8064 && height == 6048 && rgba && stride >= 4 * w);
    uint64_t hash = UINT64_C(14695981039346656037);
    for (int y = 0; y < height; y++)
        for (int x = 0; x < 4 * w; x++)
            hash = (hash ^ rgba[(size_t)y * stride + x]) * UINT64_C(1099511628211);
    printf("retry %dx%d %016" PRIx64 " tiles=%d polls=%d\n", w, height, hash, retry.completed,
           retry.polls);
    heif_image_release(image);
    heif_image_handle_release(h);
    heif_decoding_options_free(o);
    heif_context_free(ctx);
    heif_deinit();
    return hash == UINT64_C(0x100fa22a39ccee22) && retry.completed == 192 && retry.polls == 192
               ? 0
               : 1;
}

#ifndef HEIF_EMBED_PROBE
int main(int argc, char **argv) {
    assert(argc == 2);
    return heif_probe_cancel(argv[1]);
}
#endif
