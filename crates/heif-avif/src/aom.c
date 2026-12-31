// SPDX-License-Identifier: LGPL-3.0-or-later
// Keep version-specific libaom types on the stack. The control settings
// follow the still-image path in libheif v1.23.7, encoder_aom.cc
// (Copyright 2017 Dirk Farin). No libheif code is linked.
#define _POSIX_C_SOURCE 200809L
#include <aom/aom_encoder.h>
#include <aom/aomcx.h>
#include <stdint.h>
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

// Matches heif_pixels::Format::chroma_id. Monochrome signals both
// subsampling flags, but only the Y plane exists.
enum { MONO = 0, I420 = 1, I422 = 2, I444 = 3 };

static int wrap_image(aom_image_t *image, const uint8_t *pixels, size_t size, unsigned w, unsigned h,
                      unsigned depth, unsigned chroma, Timing *timing) {
    (void)timing;
    // The pointers in aom_image_t are mutable, but aom_codec_encode reads
    // the samples with denoising disabled (default). All lengths are bytes.
    const int high = depth > 8;
    const aom_img_fmt_t fmt = chroma == I444 ? (high ? AOM_IMG_FMT_I44416 : AOM_IMG_FMT_I444) :
                              chroma == I422 ? (high ? AOM_IMG_FMT_I42216 : AOM_IMG_FMT_I422) :
                                               (high ? AOM_IMG_FMT_I42016 : AOM_IMG_FMT_I420);
    const unsigned sx = chroma != I444, sy = chroma <= I420;
    const size_t bytes = high ? 2u : 1u;
    const size_t uv_stride = chroma == MONO ? 0 : ((w + sx) >> sx) * bytes;
    const size_t uv_len = uv_stride * ((h + sy) >> sy);
    const size_t y_len = w * bytes * h;
    if (chroma == MONO || (((w & sx) || (h & sy)) && size == y_len + 2 * uv_len)) {
        // aom_img_wrap always forms three plane pointers and rounds each
        // subsampled luma dimension to even. Neither assumption is safe for
        // tight odd-sized planes or a Y-only buffer. Use a public descriptor.
        if (size != y_len + 2 * uv_len) return -1;
        *image = (aom_image_t){
            .fmt = fmt, .monochrome = chroma == MONO,
            .w = w, .h = h, .bit_depth = high ? 16 : 8,
            .d_w = w, .d_h = h, .r_w = w, .r_h = h,
            .x_chroma_shift = sx, .y_chroma_shift = sy,
            .planes = { (uint8_t *)pixels,
                        chroma == MONO ? NULL : (uint8_t *)pixels + y_len,
                        chroma == MONO ? NULL : (uint8_t *)pixels + y_len + uv_len },
            .stride = { (int)(w * bytes), (int)uv_stride, (int)uv_stride },
            .sz = size, .bps = (chroma == I444 ? 24 : chroma == I422 ? 16 : 12) * (int)bytes,
        };
    } else {
        // Even subsampled planes or padded I420 from RGB8 conversion.
        const size_t stride = uv_stride << sx;
        const size_t stored_y = uv_len << (sx + sy);
        if (size != stored_y + 2 * uv_len) return -1;
        aom_image_t *wrapped;
        NATIVE(wrapped = aom_img_wrap(image, fmt, w, h, 1, (uint8_t *)pixels));
        if (!wrapped || image->stride[0] != (int)stride || image->stride[1] != (int)uv_stride ||
            image->stride[2] != (int)uv_stride || image->planes[0] != pixels ||
            image->planes[1] != pixels + stored_y || image->planes[2] != pixels + stored_y + uv_len)
            return -1;
    }

    return 0;
}

// Matches encoder::StillControls. A null pointer preserves the native API defaults.
typedef struct {
    uint32_t primaries, transfer, matrix, full_range;
    uint32_t speed, tune, min_q, max_q, realtime, auto_tiles, intrabc;
    int32_t cq;
} StillControls;

int heif_rs_aom_has_iq(void) {
#ifdef AOM_HAVE_TUNE_IQ
    return 1;
#else
    return 0;
#endif
}

int heif_rs_av1(const uint8_t *pixels, size_t size, unsigned w, unsigned h, unsigned quality,
                unsigned threads, unsigned depth, unsigned chroma, unsigned hdr_transfer, unsigned position, int identity, int alpha, int lossless,
                const StillControls *s,
                void (*packet)(void *, const uint8_t *, size_t),
                void *output, Timing *timing) {
    (void)timing;
    const int high = depth == 10 || depth == 12;
    if (position > 2 || (position && chroma != I420)) return -1;
    if (hdr_transfer && (alpha || identity || chroma != I420 || depth != 10 ||
                         (hdr_transfer != 16 && hdr_transfer != 18))) return -1;
    if ((alpha && chroma != MONO) || chroma > I444 || (!high && depth != 8) ||
        (identity && (chroma != I444 || depth == 12 || !lossless)) ||
        (high && (uintptr_t)pixels % _Alignof(uint16_t))) return -1;
    int version;
    NATIVE(version = aom_codec_version());
    // Upstream's large-image guard for a known libaom 3.6.0 issue.
    if (version == 0x030600 && (w > 16384 || h > 8704 || w*h > 8192*4352)) return -1;
    aom_codec_iface_t *iface;
    aom_codec_enc_cfg_t cfg;
    aom_codec_err_t error;
    NATIVE(iface = aom_codec_av1_cx());
    if (high) {
        aom_codec_caps_t caps;
        NATIVE(caps = aom_codec_get_caps(iface));
        if (!(caps & AOM_CODEC_CAP_HIGHBITDEPTH)) return -1;
    }
    if (s && (s->speed > 10 || s->tune > 3 || s->min_q > s->max_q || s->max_q > 63 ||
              s->realtime > 1 || s->full_range > 1 || s->auto_tiles > 1 || s->intrabc > 1 ||
              s->cq > 63 || (s->tune == 3 && (!heif_rs_aom_has_iq() || lossless)))) return -1;
    unsigned usage = s && s->realtime ? AOM_USAGE_REALTIME : AOM_USAGE_ALL_INTRA;
    NATIVE(error = aom_codec_enc_config_default(iface, &cfg, usage));
    if (error) return -1;
    cfg.g_w = w;
    cfg.g_h = h;
    cfg.g_limit = 1;
    cfg.g_lag_in_frames = 0;
    cfg.g_threads = threads;
    cfg.kf_mode = AOM_KF_DISABLED;
    cfg.kf_max_dist = 0;
    // Professional profile is required for every 12-bit input and for 4:2:2.
    cfg.g_profile = (depth == 12 || chroma == I422) ? 2 : chroma == I444 ? 1 : 0;
    cfg.monochrome = chroma == MONO;
    cfg.g_bit_depth = (aom_bit_depth_t)depth;
    cfg.g_input_bit_depth = depth;
    cfg.g_timebase = (aom_rational_t){1,25};
    cfg.rc_end_usage = AOM_Q;
    cfg.rc_min_quantizer = s ? s->min_q : 0;
    cfg.rc_max_quantizer = s ? s->max_q : (lossless ? 0 : 63);

    aom_image_t image;
    if (wrap_image(&image, pixels, size, w, h, depth, chroma, timing)) return -1;

    aom_codec_ctx_t ctx = {0};
    NATIVE(error = aom_codec_enc_init(&ctx, iface, &cfg, high ? AOM_CODEC_USE_HIGHBITDEPTH : 0));
    if (error) return -1;
    unsigned cq = ((100 - quality) * 63 + 50) / 100;
    // alpha=1 selects the automatic alpha metric, alpha=2 retains
    // explicit SSIM for the fully lossless preset. Both omit color metadata.
    aom_tune_metric tune = alpha == 1 ? AOM_TUNE_PSNR : AOM_TUNE_SSIM;
#ifdef AOM_HAVE_TUNE_IQ
    if ((s && s->tune == 3) ||
        (!alpha && !lossless && version >= 0x030d00 &&
         (!s || (!s->tune && s->matrix != 0 && (!s->realtime || version >= 0x030e00))))) {
        tune = AOM_TUNE_IQ;
        cq = iq_level(quality);
    }
#endif
    if (s && s->tune == 1) tune = AOM_TUNE_PSNR;
    if (s && s->tune == 2) tune = AOM_TUNE_SSIM;
    if (s && s->cq >= 0) cq = (unsigned)s->cq;
    CONTROL(AOME_SET_CPUUSED, s ? (int)s->speed : 6);
    CONTROL(AOME_SET_CQ_LEVEL, cq);
    if (threads > 1) CONTROL(AV1E_SET_ROW_MT, 1);
#ifdef AOM_CTRL_AV1E_SET_AUTO_TILES
    CONTROL(AV1E_SET_AUTO_TILES, s ? s->auto_tiles : 0u);
#endif
    CONTROL(AV1E_SET_COLOR_RANGE, s ? (int)s->full_range : (hdr_transfer ? 0 : 1));
    CONTROL(AV1E_SET_CHROMA_SAMPLE_POSITION, chroma >= I422 ? AOM_CSP_COLOCATED : (int)position);
    if (!alpha) {
        CONTROL(AV1E_SET_COLOR_PRIMARIES, s ? (int)s->primaries : (hdr_transfer ? 9 : 1));
        CONTROL(AV1E_SET_MATRIX_COEFFICIENTS, s ? (int)s->matrix : (hdr_transfer ? 9 : (identity ? 0 : 6)));
        CONTROL(AV1E_SET_TRANSFER_CHARACTERISTICS, s ? s->transfer : (hdr_transfer ? hdr_transfer : 13));
    }
    CONTROL(AOME_SET_TUNING, tune);
    if (lossless) CONTROL(AV1E_SET_LOSSLESS, 1u);
#ifdef AOM_CTRL_AV1E_SET_SKIP_POSTPROC_FILTERING
    if (!s || !s->realtime) CONTROL(AV1E_SET_SKIP_POSTPROC_FILTERING, 1);
#endif
    CONTROL(AV1E_SET_ENABLE_INTRABC, s ? (int)s->intrabc : 1);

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

#include "sequence.h"

typedef struct {
    aom_codec_ctx_t ctx;
    SequenceConfig config;
    aom_codec_iter_t iter;
} Av1Sequence;

void heif_rs_aom_sequence_close(Av1Sequence *seq) {
    aom_codec_destroy(&seq->ctx);
    free(seq);
}

Av1Sequence *heif_rs_aom_sequence_new(const SequenceConfig *s, SequencePacket *headers) {
    (void)headers; // av1C is derived from the first in-band sequence header.
    if (!valid_sequence(s)) return NULL;
    if (aom_codec_version() == 0x030600 &&
        (s->width > 16384 || s->height > 8704 || s->width*s->height > 8192*4352)) return NULL;
    aom_codec_iface_t *iface = aom_codec_av1_cx();
    if (s->depth > 8 && !(aom_codec_get_caps(iface) & AOM_CODEC_CAP_HIGHBITDEPTH)) return NULL;
    aom_codec_enc_cfg_t cfg;
    // The libheif profile chooses the all-intra preset for either spelling
    // of an intra sequence. Keep the unprofiled Rust encoder unchanged.
    const int intra = s->content && s->keyint == 1;
    unsigned usage = intra ? AOM_USAGE_ALL_INTRA : AOM_USAGE_GOOD_QUALITY;
    if (aom_codec_enc_config_default(iface, &cfg, usage)) return NULL;
    cfg.g_w = s->width;
    cfg.g_h = s->height;
    cfg.g_profile = s->depth == 12 || s->chroma == I422 ? 2 : s->chroma == I444 ? 1 : 0;
    cfg.g_bit_depth = (aom_bit_depth_t)s->depth;
    cfg.g_input_bit_depth = s->depth;
    cfg.monochrome = s->chroma == MONO;
    cfg.g_threads = s->threads;
    cfg.g_lag_in_frames = 0;
    cfg.g_timebase = (aom_rational_t){1, 25};
    cfg.rc_end_usage = AOM_Q;
    if (s->min_q > s->max_q || s->max_q > 63) return NULL;
    cfg.rc_min_quantizer = s->lossless ? 0 : s->min_q;
    cfg.rc_max_quantizer = s->lossless ? 0 : s->max_q;
    cfg.kf_mode = AOM_KF_DISABLED;
    if (!s->content || s->keyint_min) cfg.kf_min_dist = s->keyint_min;
    if (s->keyint) cfg.kf_max_dist = s->keyint == 1 ? 0 : s->keyint;
    Av1Sequence *seq = calloc(1, sizeof(*seq));
    if (!seq) return NULL;
    seq->config = *s;
    aom_codec_ctx_t *c = &seq->ctx;
    if (aom_codec_enc_init(c, iface, &cfg, s->depth > 8 ? AOM_CODEC_USE_HIGHBITDEPTH : 0)) {
        free(seq);
        return NULL;
    }
    unsigned cq = ((100 - s->quality) * 63 + 50) / 100;
    aom_tune_metric tune = s->alpha && s->content == 1 ? AOM_TUNE_PSNR : AOM_TUNE_SSIM;
#ifdef AOM_HAVE_TUNE_IQ
    if (s->content == 1 && !s->alpha && !s->lossless && s->matrix &&
        aom_codec_version() >= (intra ? 0x030d00 : 0x030e00)) {
        tune = AOM_TUNE_IQ;
        cq = iq_level(s->quality);
    }
#endif
    if ((s->content && aom_codec_control(c, AOME_SET_TUNING, tune)) ||
#ifdef AOM_CTRL_AV1E_SET_SKIP_POSTPROC_FILTERING
        (intra && aom_codec_control(c, AV1E_SET_SKIP_POSTPROC_FILTERING, 1)) ||
#endif
        aom_codec_control(c, AOME_SET_CPUUSED, 6) ||
        aom_codec_control(c, AOME_SET_CQ_LEVEL, cq) ||
        aom_codec_control(c, AV1E_SET_LOSSLESS, s->lossless) ||
        aom_codec_control(c, AV1E_SET_COLOR_RANGE, (int)s->full_range) ||
        aom_codec_control(c, AV1E_SET_COLOR_PRIMARIES, (int)s->primaries) ||
        aom_codec_control(c, AV1E_SET_TRANSFER_CHARACTERISTICS, (int)s->transfer) ||
        aom_codec_control(c, AV1E_SET_MATRIX_COEFFICIENTS, (int)s->matrix)) {
        heif_rs_aom_sequence_close(seq);
        return NULL;
    }
    return seq;
}

static const aom_codec_cx_pkt_t *next_frame(Av1Sequence *seq) {
    const aom_codec_cx_pkt_t *pkt;
    while ((pkt = aom_codec_get_cx_data(&seq->ctx, &seq->iter))) {
        if (pkt->kind == AOM_CODEC_CX_FRAME_PKT) return pkt;
    }
    return NULL;
}

int heif_rs_aom_sequence_push(Av1Sequence *seq, const uint8_t *data, size_t size,
                              int64_t index, SequencePacket *out) {
    // Zero lag, one spatial layer and no frame dropping. Never silently
    // discard a second packet if these constraints change.
    if (seq->iter && next_frame(seq)) return -1;
    const SequenceConfig *s = &seq->config;
    aom_image_t img;
    if (data && ((s->depth > 8 && ((uintptr_t)data & 1)) ||
        wrap_image(&img, data, size, s->width, s->height, s->depth, s->chroma, NULL))) return -1;
    if (aom_codec_encode(&seq->ctx, data ? &img : NULL, index, data ? 1 : 0, 0)) return -1;
    seq->iter = NULL;
    const aom_codec_cx_pkt_t *pkt = next_frame(seq);
    if (!pkt) return 0;
    out->index = pkt->data.frame.pts;
    out->sync = !!(pkt->data.frame.flags & AOM_FRAME_IS_KEY);
    out->size = pkt->data.frame.sz;
    out->data = pkt->data.frame.buf;
    return 1;
}
