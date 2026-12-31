// SPDX-License-Identifier: LGPL-3.0-or-later
// libaom SVC generator and independent dav1d whole-packet reader.
#include <aom/aomcx.h>
#include <aom/aom_encoder.h>
#include <dav1d/dav1d.h>
#include <stdio.h>
#include <string.h>
#include <stdlib.h>
#include <assert.h>

static void generate(void) {
    aom_codec_ctx_t c = {0};
    const aom_codec_iface_t *api = aom_codec_av1_cx();
    aom_codec_enc_cfg_t cfg;
    assert(aom_codec_enc_config_default(api, &cfg, AOM_USAGE_REALTIME) == AOM_CODEC_OK);
    cfg.g_w = 64;
    cfg.g_h = 64;
    cfg.g_threads = 1;
    cfg.g_lag_in_frames = 0;
    cfg.rc_end_usage = AOM_CBR;
    cfg.rc_target_bitrate = 300;
    assert(aom_codec_enc_init(&c, api, &cfg, 0) == AOM_CODEC_OK);
    assert(aom_codec_control(&c, AOME_SET_CPUUSED, 8) == AOM_CODEC_OK);
    assert(aom_codec_control(&c, AV1E_SET_COLOR_PRIMARIES, 1) == AOM_CODEC_OK);
    assert(aom_codec_control(&c, AV1E_SET_TRANSFER_CHARACTERISTICS, 13) == AOM_CODEC_OK);
    assert(aom_codec_control(&c, AV1E_SET_MATRIX_COEFFICIENTS, 6) == AOM_CODEC_OK);
    assert(aom_codec_control(&c, AV1E_SET_COLOR_RANGE, 1) == AOM_CODEC_OK);
    aom_svc_params_t svc = {.number_spatial_layers = 1,
                            .number_temporal_layers = 2,
                            .max_quantizers = {48, 48},
                            .min_quantizers = {12, 12},
                            .scaling_factor_num = {1},
                            .scaling_factor_den = {1},
                            .layer_target_bitrate = {150, 300},
                            .framerate_factor = {2, 1}};
    assert(aom_codec_control(&c, AV1E_SET_SVC_PARAMS, &svc) == AOM_CODEC_OK);
    aom_image_t image = {0};
    assert(aom_img_alloc(&image, AOM_IMG_FMT_I420, 64, 64, 1));
    FILE *f = fopen("temporal.obu", "wb");
    assert(f);
    for (int i = 0; i < 4; ++i) {
        aom_svc_layer_id_t id = {.spatial_layer_id = 0, .temporal_layer_id = i % 2};
        for (int k = 0; k < 3; ++k) {
            int n = k ? 32 : 64;
            for (int y = 0; y < n; ++y)
                for (int x = 0; x < n; ++x)
                    image.planes[k][image.stride[k] * y + x] =
                        (unsigned char)(i * 57 + x * 5 + y * 3 + k * 65);
        }
        assert(aom_codec_control(&c, AV1E_SET_SVC_LAYER_ID, &id) == AOM_CODEC_OK);
        assert(aom_codec_encode(&c, &image, i, 1, 0) == AOM_CODEC_OK);
        aom_codec_iter_t it = NULL;
        const aom_codec_cx_pkt_t *pkt;
        int seen = 0;
        while ((pkt = aom_codec_get_cx_data(&c, &it)))
            if (pkt->kind == AOM_CODEC_CX_FRAME_PKT) {
                assert(fwrite(pkt->data.frame.buf, 1, pkt->data.frame.sz, f) == pkt->data.frame.sz);
                seen++;
            }
        assert(seen == 1);
    }
    aom_img_free(&image);
    assert(!fclose(f) && aom_codec_destroy(&c) == AOM_CODEC_OK);
}

static void reference(int op) {
    uint8_t buf[65536];
    FILE *f = fopen("temporal.obu", "rb");
    assert(f);
    size_t n = fread(buf, 1, sizeof buf, f);
    assert(feof(f) && n && !fclose(f));
    Dav1dSequenceHeader hdr;
    assert(!dav1d_parse_sequence_header(&hdr, buf, n));
    assert(hdr.num_operating_points == 2);
    printf("%d,%d", op, hdr.operating_points[op].idc);
    Dav1dSettings settings;
    dav1d_default_settings(&settings);
    settings.n_threads = 1;
    settings.operating_point = op;
    settings.all_layers = 1;
    Dav1dContext *ctx = NULL;
    assert(!dav1d_open(&ctx, &settings));
    Dav1dData packet = {0};
    uint8_t *dst = dav1d_data_create(&packet, n);
    assert(dst);
    memcpy(dst, buf, n);
    assert(!dav1d_send_data(ctx, &packet));
    for (int i = 0; i < 6; ++i) {
        Dav1dPicture pic = {0};
        int result = dav1d_get_picture(ctx, &pic);
        if (result == DAV1D_ERR(EAGAIN))
            result = dav1d_get_picture(ctx, &pic);
        if (result == DAV1D_ERR(EAGAIN))
            break;
        assert(!result && pic.frame_hdr && pic.p.w == 64 && pic.p.h == 64 && pic.p.bpc == 8 &&
               pic.p.layout == DAV1D_PIXEL_LAYOUT_I420);
        printf(",%d", pic.frame_hdr->temporal_id);
        char path[128];
        snprintf(path, sizeof path, "dav1d-%d-%d.yuv", op, i);
        FILE *out = fopen(path, "wb");
        assert(out);
        for (int c = 0; c < 3; ++c) {
            int width = c ? 32 : 64;
            for (int y = 0; y < width; ++y)
                assert(fwrite((const uint8_t *)pic.data[c] + y * pic.stride[c != 0], 1, width, out) ==
                       (size_t)width);
        }
        assert(!fclose(out));
        dav1d_picture_unref(&pic);
    }
    dav1d_close(&ctx);
    putchar('\n');
}

int main(void) {
    generate();
    reference(0);
    reference(1);
}
