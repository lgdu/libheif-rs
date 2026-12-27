// SPDX-License-Identifier: LGPL-3.0-or-later
// Reference path for the public AV1 fixtures. Submit the complete bitstream
// to dav1d with all_layers enabled, independently of a1lx offsets.
#include <dav1d/dav1d.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

static int emit(const Dav1dPicture *pic) {
    const int w = pic->p.w, h = pic->p.h;
    const int spatial = pic->frame_hdr->spatial_id;
    if (w <= 0 || h <= 0 || pic->p.bpc != 8 || spatial < 0 || spatial > 3) return 0;
    const unsigned n = pic->seq_hdr->num_operating_points;
    int point = -1;
    for (unsigned i = 0; i < n; ++i) {
        unsigned mask = pic->seq_hdr->operating_points[i].idc >> 8;
        if (n == 1 || mask == (2u << spatial) - 1) {
            point = (int) i;
            break;
        }
    }
    if (point < 0) return 0;
    printf("%d %d %d %d\n", spatial, point, w, h);
    int planes = pic->p.layout == DAV1D_PIXEL_LAYOUT_I400 ? 1 : 3;
    for (int c = 0; c < planes; ++c) {
        int pw = c && pic->p.layout != DAV1D_PIXEL_LAYOUT_I444 ? (w + 1) / 2 : w;
        int ph = c && pic->p.layout == DAV1D_PIXEL_LAYOUT_I420 ? (h + 1) / 2 : h;
        const uint8_t *p = pic->data[c];
        for (int y = 0; y < ph; ++y)
            if (fwrite(p + y * pic->stride[c != 0], 1, pw, stdout) != (size_t) pw)
                return 0;
    }
    return 1;
}

int main(int argc, char **argv) {
    if (argc != 2) return 1;
    size_t n = strtoul(argv[1], NULL, 10);
    if (!n || n > (256u << 20)) return 1;
    Dav1dSettings settings;
    dav1d_default_settings(&settings);
    settings.n_threads = 1;
    settings.all_layers = 1;
    settings.max_frame_delay = 1;
    settings.frame_size_limit = 4096u * 4096;
    Dav1dContext *ctx = NULL;
    if (dav1d_open(&ctx, &settings) < 0) return 2;
    Dav1dData packet = {0};
    uint8_t *bytes = dav1d_data_create(&packet, n);
    int status = 2;
    if (bytes && fread(bytes, 1, n, stdin) == n) {
        for (int i = 0; i <= 4; ++i) {
            if (packet.sz && dav1d_send_data(ctx, &packet) < 0) break;
            Dav1dPicture picture = {0};
            int ret = dav1d_get_picture(ctx, &picture);
            if (ret == DAV1D_ERR(EAGAIN) && !packet.sz) {
                if (i > 0) status = 0;
                break;
            }
            if (ret < 0) break;
            int ok = emit(&picture);
            dav1d_picture_unref(&picture);
            if (!ok) break;
        }
    }
    dav1d_data_unref(&packet);
    dav1d_close(&ctx);
    return status;
}
