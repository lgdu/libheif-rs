// SPDX-License-Identifier: LGPL-3.0-or-later
// A progress callback requests cancellation on the first or last dispatch of
// each layer. The next *admitted* decode can independently report a codec error.
// The image, the selected backend and the original handle are never changed.
#include "../author.h"
#include <dav1d/dav1d.h>
#include <libde265/de265.h>
#include <errno.h>
#include <stdatomic.h>
#include <inttypes.h>

static atomic_int pending, injected, admitted;
static atomic_int polls, begins, ends, completed;
static int point, mode;
static int refuse(void) {
    ++admitted;
    if (!atomic_exchange(&pending, 0))
        return 0;
    ++injected;
    return 1;
}
int dav1d_open(Dav1dContext **c, const Dav1dSettings *s) {
    int (*next)(Dav1dContext **, const Dav1dSettings *) = dlsym(RTLD_NEXT, "dav1d_open");
    assert(next);
    if (refuse())
        return DAV1D_ERR(ENOMEM);
    return next(c, s);
}
de265_error de265_decode(de265_decoder_context *c, int *more) {
    de265_error (*next)(de265_decoder_context *, int *) = dlsym(RTLD_NEXT, "de265_decode");
    assert(next);
    if (refuse()) {
        if (more)
            *more = 0;
        return DE265_ERROR_OUT_OF_MEMORY;
    }
    return next(c, more);
}
static void start(heif_progress_step step, int total, void *data) {
    assert(step == heif_progress_step_total && total > 0 && !data);
    ++begins;
}
static void update(heif_progress_step step, int n, void *data) {
    assert(step == heif_progress_step_total && n >= 0 && !data);
    if (n)
        ++completed;
}
static int stop(void *data) {
    assert(!data);
    if (++polls != point)
        return 0;
    if (mode & 2)
        pending = 1;
    return mode & 1;
}
static void finish(heif_progress_step step, void *data) {
    assert(step == heif_progress_step_total && !data);
    ++ends;
}
static uint64_t hash(heif_image *im) {
    size_t stride = 0;
    const uint8_t *p = heif_image_get_plane_readonly2(im, heif_channel_interleaved, &stride);
    int w = heif_image_get_primary_width(im), h = heif_image_get_primary_height(im);
    assert(p && w == 108 && h == 114 && stride >= (size_t)w * 8);
    uint64_t value = UINT64_C(14695981039346656037);
    for (int y = 0; y < h; y++)
        for (int x = 0; x < w * 8; x++)
            value = (value ^ p[stride * y + x]) * UINT64_C(1099511628211);
    return value;
}
static heif_error attempt(heif_image_handle *handle, heif_decoding_options *o, int when, int which,
                          heif_image **result) {
    mode = which;
    point = when;
    pending = injected = admitted = polls = begins = ends = completed = 0;
    *result = NULL;
    return heif_decode_image(handle, result, heif_colorspace_RGB, heif_chroma_interleaved_RRGGBBAA_LE, o);
}
int main(int argc, char **argv) {
    assert(argc == 6);
    init(argv[1]);
    heif_context *ctx = heif_context_alloc();
    heif_context_set_max_decoding_threads(ctx, atoi(argv[3]));
    OK(heif_context_read_from_file(ctx, argv[2], NULL));
    heif_image_handle *h = NULL;
    OK(heif_context_get_primary_image_handle(ctx, &h));
    heif_decoding_options *o = heif_decoding_options_alloc();
    o->strict_decoding = 1;
    o->num_codec_threads = 1;
    o->start_progress = start;
    o->on_progress = update;
    o->end_progress = finish;
    o->cancel_decoding = stop;
    o->progress_user_data = NULL;
    heif_security_limits *limits = heif_context_get_security_limits(ctx);
    limits->max_total_memory = strtoull(argv[4], NULL, 10);
    int loops = atoi(argv[5]);
    heif_image *im = NULL;
    for (int m = 0; m <= (loops ? 3 : 0); m++) {
        int stops[] = {1, 4, 5, 8};
        for (int j = 0; j < (m ? 4 : 1); j++) {
            int when = m ? stops[j] : 0;
            for (int i = 0; i < (m ? loops : 1); i++) {
                heif_error e = attempt(h, o, when, m, &im);
                printf("%d,%d,%d,%d/%d,%d,%d,%d,%d,%d,%d,%016" PRIx64 "\n", m, when, i, e.code, e.subcode,
                       (int)polls, (int)begins, (int)ends, (int)completed, (int)injected, (int)admitted,
                       im ? hash(im) : 0);
                if (im)
                    heif_image_release(im);
            }
            if (m) {
                heif_error retry = attempt(h, o, 0, 0, &im);
                printf("retry,%d/%d,%016" PRIx64 "\n", retry.code, retry.subcode, im ? hash(im) : 0);
                if (im)
                    heif_image_release(im);
            }
        }
    }
    if (loops) {
        // While the first decoded allocation remains live the minimum budget
        // cannot admit another frame. Releasing the frame restores the credit.
        heif_image *held = NULL;
        OK(attempt(h, o, 0, 0, &held));
        heif_error extra = attempt(h, o, 0, 0, &im);
        if (im)
            heif_image_release(im);
        heif_image_release(held);
        heif_error last = attempt(h, o, 0, 0, &im);
        printf("held,%d/%d,%d/%d,%016" PRIx64 "\n", extra.code, extra.subcode, last.code, last.subcode,
               im ? hash(im) : 0);
        if (im)
            heif_image_release(im);
    }
    heif_decoding_options_free(o);
    heif_image_handle_release(h);
    heif_context_free(ctx);
    heif_deinit();
}
