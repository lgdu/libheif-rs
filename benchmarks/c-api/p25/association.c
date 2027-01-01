// SPDX-License-Identifier: LGPL-3.0-or-later
// Delay one of two colour packets until the other tile's progress callback.
// Never change the packet, decoder settings, alpha input or image contents.
#include "../author.h"
#include <dav1d/dav1d.h>
#include <libde265/de265.h>
#include <pthread.h>
#include <inttypes.h>

static pthread_mutex_t mutex = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t changed = PTHREAD_COND_INITIALIZER;
static uint8_t suffix[2][32];
static int gated, first, progress, seen[2], winner, updates;

static void admit(const uint8_t *data, size_t size) {
    if (size < 32)
        return;
    for (int i = 0; i < 2; ++i) {
        if (memcmp(data + size - 32, suffix[i], 32))
            continue;
        pthread_mutex_lock(&mutex);
        ++seen[i];
        while (gated && i != first && !progress)
            pthread_cond_wait(&changed, &mutex);
        if (winner < 0)
            winner = i;
        pthread_mutex_unlock(&mutex);
    }
}
de265_error de265_push_NAL(de265_decoder_context *ctx, const void *ptr, int length,
                           de265_PTS pts, void *user) {
    de265_error (*next)(de265_decoder_context *, const void *, int, de265_PTS, void *) =
        dlsym(RTLD_NEXT, "de265_push_NAL");
    assert(next && length >= 0);
    admit(ptr, (size_t)length);
    return next(ctx, ptr, length, pts, user);
}
int dav1d_send_data(Dav1dContext *ctx, Dav1dData *packet) {
    int (*next)(Dav1dContext *, Dav1dData *) = dlsym(RTLD_NEXT, "dav1d_send_data");
    assert(next && packet);
    admit(packet->data, packet->sz);
    return next(ctx, packet);
}
static void update(heif_progress_step step, int n, void *data) {
    assert(!data && step == heif_progress_step_total);
    pthread_mutex_lock(&mutex);
    assert(n == updates++);
    progress = n;
    pthread_cond_broadcast(&changed);
    pthread_mutex_unlock(&mutex);
}
static void summarize(const heif_image *img) {
    for (int c = 0; c <= 10; c++) {
        heif_channel ch = (heif_channel)c;
        if (!heif_image_has_channel(img, ch))
            continue;
        size_t stride;
        const uint8_t *ptr = heif_image_get_plane_readonly2(img, ch, &stride);
        int w = heif_image_get_width(img, ch), h = heif_image_get_height(img, ch);
        size_t size = (size_t)w * ((heif_image_get_bits_per_pixel(img, ch) + 7) / 8);
        assert(ptr && w > 0 && h > 0 && stride >= size);
        uint64_t value = UINT64_C(14695981039346656037);
        for (int y = 0; y < h; y++)
            for (size_t x = 0; x < size; x++)
                value = (value ^ ptr[y * stride + x]) * UINT64_C(1099511628211);
        printf("%d:%d:%d:%016" PRIx64 " ", c, w, h, value);
    }
}
int main(int argc, char **argv) {
    assert(argc == 8);
    init(argv[1]);
    for (int i = 0; i < 2; ++i) {
        FILE *in = fopen(argv[3+i], "rb");
        assert(in && !fseek(in, -32, SEEK_END) && fread(suffix[i], 1, 32, in) == 32);
        fclose(in);
    }
    assert(memcmp(suffix[0], suffix[1], 32));
    first = atoi(argv[5]);
    gated = first >= 0;
    for (int pass = 0; pass < 2; ++pass) {
        heif_context *ctx = heif_context_alloc();
        heif_context_set_max_decoding_threads(ctx, gated ? 2 : 0);
        OK(heif_context_read_from_file(ctx, argv[2], NULL));
        heif_image_handle *handle = NULL;
        OK(heif_context_get_primary_image_handle(ctx, &handle));
        heif_decoding_options *o = heif_decoding_options_alloc();
        o->num_codec_threads = 1;
        o->strict_decoding = atoi(argv[6]);
        o->on_progress = update;
        progress = updates = seen[0] = seen[1] = 0;
        winner = -1;
        heif_image *img = NULL;
        int chroma = atoi(argv[7]);
        OK(heif_decode_image(handle, &img, chroma == 99 ? 99 : heif_colorspace_RGB, chroma, o));
        assert(winner == (gated ? first : 0) && seen[0] && seen[1] && progress == 2 && updates == 3);
        printf("%d,%d,%d,", winner, heif_image_is_premultiplied_alpha(img),
               heif_image_get_decoding_warnings(img, 0, NULL, 0));
        summarize(img);
        puts("");
        heif_image_release(img);
        heif_decoding_options_free(o);
        heif_image_handle_release(handle);
        heif_context_free(ctx);
    }
    heif_deinit();
}
