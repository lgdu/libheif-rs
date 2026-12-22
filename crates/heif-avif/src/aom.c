// SPDX-License-Identifier: LGPL-3.0-or-later
// Keep version-specific libaom types on the stack. The control settings
// follow the 8-bit still-image path in libheif v1.23.7, encoder_aom.cc
// (Copyright 2017 Dirk Farin). No libheif code is linked.
#define _POSIX_C_SOURCE 200809L
#include <aom/aom_encoder.h>
#include <aom/aomcx.h>
#include "timing.h"

#ifdef AOM_HAVE_TUNE_IQ
// Piecewise quality mapping from libavif's tune=iq curve, rounded to nearest.
static unsigned iq_level(unsigned q) {
    if (q <= 6) return 63 - q / 3;
    if (q <= 28) return 61 - (q - 7 + 1) / 2;
    if (q <= 53) return 50 - ((q - 29) * 3 + 2) / 5;
    if (q <= 99) return 35 - ((q - 54) * 3 + 2) / 4;
    return 0;
}
#endif

#define CHECK(call) do { NATIVE(error = (call)); if (error) goto done; } while (0)
#define CONTROL(id, value) CHECK(aom_codec_control(&ctx, id, value))

int heif_rs_av1(uint8_t *pixels, size_t size, unsigned w, unsigned h, unsigned quality,
                unsigned threads, void (*packet)(void *, const uint8_t *, size_t),
                void *output, Timing *timing) {
    (void)timing;
    int version;
    NATIVE(version = aom_codec_version());
    // Upstream's large-image guard for a known libaom 3.6.0 issue.
    if (version == 0x030600 && (w > 16384 || h > 8704 || w*h > 8192*4352)) return -1;
    aom_codec_iface_t *iface;
    aom_codec_enc_cfg_t cfg;
    aom_codec_err_t error;
    NATIVE(iface = aom_codec_av1_cx());
    NATIVE(error = aom_codec_enc_config_default(iface, &cfg, AOM_USAGE_ALL_INTRA));
    if (error) return -1;
    cfg.g_w = w;
    cfg.g_h = h;
    cfg.g_limit = 1;
    cfg.g_lag_in_frames = 0;
    cfg.g_threads = threads;
    cfg.kf_mode = AOM_KF_DISABLED;
    cfg.kf_max_dist = 0;
    cfg.g_profile = 0;
    cfg.g_bit_depth = AOM_BITS_8;
    cfg.g_input_bit_depth = 8;
    cfg.g_timebase = (aom_rational_t){1,25};
    cfg.rc_end_usage = AOM_Q;
    cfg.rc_min_quantizer = 0;
    cfg.rc_max_quantizer = 63;

    // Wrap the single Rust allocation. Full and partial chroma blocks use
    // the same even storage dimensions, while d_w/d_h stay unpadded.
    aom_image_t image;
    aom_image_t *wrapped;
    size_t stride = (w + 1u) & ~1u;
    size_t y_len = stride * ((h + 1u) & ~1u);
    if (size != y_len + y_len / 2) return -1;
    NATIVE(wrapped = aom_img_wrap(&image, AOM_IMG_FMT_I420, w, h, 1, pixels));
    if (!wrapped || image.stride[0] != (int)stride || image.stride[1] != (int)stride / 2 ||
        image.stride[2] != (int)stride / 2 || image.planes[0] != pixels ||
        image.planes[1] != pixels + y_len || image.planes[2] != pixels + y_len + y_len/4)
        return -1;

    aom_codec_ctx_t ctx = {0};
    NATIVE(error = aom_codec_enc_init(&ctx, iface, &cfg, 0));
    if (error) return -1;
    unsigned cq = ((100 - quality) * 63 + 50) / 100;
    aom_tune_metric tune = AOM_TUNE_SSIM;
#ifdef AOM_HAVE_TUNE_IQ
    if (version >= 0x030d00) {
        tune = AOM_TUNE_IQ;
        cq = iq_level(quality);
    }
#endif
    CONTROL(AOME_SET_CPUUSED, 6);
    CONTROL(AOME_SET_CQ_LEVEL, cq);
    if (threads > 1) CONTROL(AV1E_SET_ROW_MT, 1);
#ifdef AOM_CTRL_AV1E_SET_AUTO_TILES
    CONTROL(AV1E_SET_AUTO_TILES, 0u);
#endif
    CONTROL(AV1E_SET_COLOR_RANGE, 1);
    CONTROL(AV1E_SET_CHROMA_SAMPLE_POSITION, AOM_CSP_UNKNOWN);
    CONTROL(AV1E_SET_COLOR_PRIMARIES, 1);
    CONTROL(AV1E_SET_MATRIX_COEFFICIENTS, 6);
    CONTROL(AV1E_SET_TRANSFER_CHARACTERISTICS, 13);
    CONTROL(AOME_SET_TUNING, tune);
#ifdef AOM_CTRL_AV1E_SET_SKIP_POSTPROC_FILTERING
    CONTROL(AV1E_SET_SKIP_POSTPROC_FILTERING, 1);
#endif
    CONTROL(AV1E_SET_ENABLE_INTRABC, 1);

    int frames = 0;
    for (int flush = 0; flush <= 1; ++flush) {
        CHECK(aom_codec_encode(&ctx, flush ? NULL : &image, -flush, 1 - flush, 0));
        aom_codec_iter_t it = NULL;
        for (;;) {
            const aom_codec_cx_pkt_t *pkt;
            NATIVE(pkt = aom_codec_get_cx_data(&ctx, &it));
            if (!pkt) break;
            if (pkt->kind != AOM_CODEC_CX_FRAME_PKT) continue;
            if (++frames != 1 || !pkt->data.frame.buf || !pkt->data.frame.sz) {
                error = AOM_CODEC_ERROR;
                goto done;
            }
            // The packet expires at the next libaom call. Serialize the
            // full container while it is live, outside the native timer.
            packet(output, pkt->data.frame.buf, pkt->data.frame.sz);
        }
    }
    if (frames != 1) error = AOM_CODEC_ERROR;
done:
    {
        aom_codec_err_t closed;
        NATIVE(closed = aom_codec_destroy(&ctx));
        return error || closed ? -1 : 0;
    }
}
