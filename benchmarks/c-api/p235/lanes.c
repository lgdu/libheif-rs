// SPDX-License-Identifier: LGPL-3.0-or-later
// Read the main and Alpha track together through the original public API.
#include "../author.h"
#include <libheif/heif_sequences.h>

static int matches(const heif_image *img, unsigned i, int alpha) {
    for (int c = alpha ? 3 : 0; c < (alpha ? 4 : 3); c++) {
        heif_channel channel = alpha ? heif_channel_Alpha : (heif_channel)c;
        int n = c == 1 || c == 2 ? 32 : 64;
        size_t stride = 0;
        const uint8_t *p = heif_image_get_plane_readonly2(img, channel, &stride);
        if (!p || stride < (size_t)n || heif_image_get_width(img, channel) != n ||
            heif_image_get_height(img, channel) != n)
            return 0;
        for (int y = 0; y < n; y++)
            for (int x = 0; x < n; x++) {
                uint8_t expect = c == 0   ? 18 + (x * 5 + y * 9 + 20 * i) % 215
                                 : c == 1 ? 97 + i
                                 : c == 2 ? 163 - i
                                          : x + 2 * y + 16 * i;
                if (p[y * stride + x] != expect)
                    return 0;
            }
    }
    return 1;
}
int main(int argc, char **argv) {
    assert(argc == 4 || (argc == 5 && !strcmp(argv[4], "unpaired")));
    init(argv[1]);
    int cfr = atoi(argv[3]);
    heif_context *ctx = heif_context_alloc();
    assert(ctx);
    heif_error e = heif_context_read_from_file(ctx, argv[2], NULL);
    heif_track *track = NULL;
    unsigned bound = 0, count = 0, color = 0, mask = 0, duration = 0, last = 0;
    if (!e.code) {
        track = heif_context_get_track(ctx, 0);
        bound = track ? (heif_track_has_alpha_channel(track) ? 2 : 1) : 0;
        if (bound == 2 || (bound == 1 && argc == 5)) {
            for (; count < 30; count++) {
                heif_image *im = NULL;
                e = heif_track_decode_next_image(track, &im, heif_colorspace_undefined,
                                                 heif_chroma_undefined, NULL);
                if (e.code)
                    break;
                assert(im);
                unsigned i = count % 14;
                int a = matches(im, i, 0), b = matches(im, i, 1);
                unsigned dt = 40 + (cfr ? 0 : i % 4);
                color += a;
                mask += b;
                duration += heif_image_get_duration(im) == dt;
                last += i == 13 && a && b && heif_image_get_duration(im) == dt;
                heif_image_release(im);
            }
        }
        if (track)
            heif_track_release(track);
    }
    printf("%u,%d/%d,%u,%u,%u,%u,%u\n", bound, e.code, e.subcode, count, color, mask, duration, last);
    heif_context_free(ctx);
    heif_deinit();
    return 0;
}
