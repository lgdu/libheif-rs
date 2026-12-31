// SPDX-License-Identifier: LGPL-3.0-or-later
// This test executable records the argument received at the codec's
// public entry point. Count requests, not OS threads or private caches.
#include "../author.h"
#include <dav1d/dav1d.h>
#include <libde265/de265.h>
static int budget = -1, calls;
int dav1d_open(Dav1dContext **c, const Dav1dSettings *s) {
    int (*next)(Dav1dContext **, const Dav1dSettings *) = dlsym(RTLD_NEXT, "dav1d_open");
    assert(next);
    ++calls;
    budget = s->n_threads;
    return next(c, s);
}
de265_error de265_start_worker_threads(de265_decoder_context *ctx, int n) {
    de265_error (*next)(de265_decoder_context *, int) = dlsym(RTLD_NEXT, "de265_start_worker_threads");
    assert(next);
    ++calls;
    budget = n;
    return next(ctx, n);
}
int main(int argc, char **argv) {
    assert(argc == 6);
    init(argv[1]);
    heif_context *c = heif_context_alloc();
    OK(heif_context_read_from_file(c, argv[2], NULL));
    heif_image_handle *h = NULL;
    OK(heif_context_get_image_handle(c, atoi(argv[3]), &h));
    heif_context_set_max_decoding_threads(c, atoi(argv[4]));
    heif_decoding_options *opts = heif_decoding_options_alloc();
    opts->num_codec_threads = atoi(argv[5]);
    heif_image *image = NULL;
    calls = 0;
    budget = -1;
    OK(heif_decode_image(h, &image, heif_colorspace_undefined, heif_chroma_undefined, opts));
    printf("%d,%d,%d\n", calls, budget, heif_image_get_primary_width(image));
    heif_decoding_options_free(opts);
    heif_image_release(image);
    heif_image_handle_release(h);
    heif_context_free(c);
    heif_deinit();
}
