// SPDX-License-Identifier: LGPL-3.0-or-later
#include "sequence.h"
#include "av1_parameters.h"
#include <svt-av1/EbSvtAv1Enc.h>

#define SVT_43 (SVT_AV1_CHECK_VERSION(4, 3, 0) && !SVT_AV1_CHECK_VERSION(4, 4, 0))

// Linux SVT 2.x shares a CPU topology table (lp_group) across handles.
// Another handle's teardown can free it during setup. Protect the entire
// setup including failure cleanup, but never hold the lock across frames.
#if defined(__linux__) && !SVT_AV1_CHECK_VERSION(3, 0, 0)
#include <pthread.h>
static pthread_mutex_t lifecycle = PTHREAD_MUTEX_INITIALIZER;
static void lock_lifecycle(void) { pthread_mutex_lock(&lifecycle); }
static void unlock_lifecycle(void) { pthread_mutex_unlock(&lifecycle); }
#else
static void lock_lifecycle(void) {}
static void unlock_lifecycle(void) {}
#endif

typedef struct {
    EbComponentType *ctx;
    EbBufferHeaderType *packet;
    uint32_t width, luma_bytes;
    int still, intra, low_delay, high_depth, submitted, flushing, finished;
} SvtEncoder;

const char *heif_rs_svt_version(void) {
    return svt_av1_get_version();
}

// The registered controls depend on the API used to compile this adapter.
uint32_t heif_rs_svt_api(void) {
#if SVT_AV1_CHECK_VERSION(4, 0, 0)
    return 4;
#elif SVT_AV1_CHECK_VERSION(3, 0, 0)
    return 3;
#else
    return 2;
#endif
}

static uint32_t tile_log2(uint32_t count) {
    uint32_t log = 0;
    while (count > 1) {
        count >>= 1;
        ++log;
    }
    return log;
}

static void release_packet(SvtEncoder *e) {
    if (e->packet) {
        svt_av1_enc_release_out_buffer(&e->packet);
        e->packet = NULL;
    }
}

void heif_rs_svt_close(void *handle) {
    SvtEncoder *e = handle;
    release_packet(e);
    lock_lifecycle();
    svt_av1_enc_deinit(e->ctx);
    svt_av1_enc_deinit_handle(e->ctx);
    unlock_lifecycle();
    free(e);
}

static SvtEncoder *open_encoder(const SequenceConfig *s, int still, int speed, const Av1Parameters *p) {
    if (!p) p = &default_params;
    if (!valid_sequence(s) || (s->lossless && !SVT_AV1_CHECK_VERSION(3, 0, 0)) ||
        speed < -1 || speed > 13 ||
        s->chroma != 1 || s->depth == 12 || ((s->width | s->height) & 1) ||
        !s->matrix || s->matrix > 255 || s->primaries > 255 || s->transfer > 255 ||
        s->width < 64 || s->height < 64 || s->width > 16384 || s->height > 8704) return NULL;

    SvtEncoder *e = calloc(1, sizeof(*e));
    if (!e) return NULL;
    EbSvtAv1EncConfiguration c = {0};
#if SVT_AV1_CHECK_VERSION(3, 0, 0)
    EbErrorType status = svt_av1_enc_init_handle(&e->ctx, &c);
#else
    EbErrorType status = svt_av1_enc_init_handle(&e->ctx, NULL, &c);
#endif
    if (status != EB_ErrorNone) {
        free(e);
        return NULL;
    }
    c.source_width = s->width;
    c.source_height = s->height;
    c.encoder_color_format = EB_YUV420;
    c.encoder_bit_depth = s->depth;
    c.color_primaries = (EbColorPrimaries)s->primaries;
    c.transfer_characteristics = (EbTransferCharacteristics)s->transfer;
    c.matrix_coefficients = (EbMatrixCoefficients)s->matrix;
    c.color_range = s->full_range ? EB_CR_FULL_RANGE : EB_CR_STUDIO_RANGE;
#if SVT_AV1_CHECK_VERSION(3, 0, 0)
    c.level_of_parallelism = s->threads;
#else
    c.logical_processors = s->threads;
    c.color_description_present_flag = 1;
    c.high_dynamic_range_input = s->depth == 10 && s->primaries == 9 &&
                                 s->transfer == 16 && s->matrix == 9;
#endif
    // Keep CRF mode even for an explicit qp, as in encoder_svt.cc.
    c.rate_control_mode = 0;
    c.min_qp_allowed = p->min_q;
    c.max_qp_allowed = p->max_q;
#if SVT_AV1_CHECK_VERSION(3, 0, 0)
    c.lossless = s->lossless || p->lossless;
#endif
#if SVT_AV1_CHECK_VERSION(4, 0, 0)
    unsigned quarter_steps = p->qp >= 0 ? (unsigned)p->qp * 4 :
                              ((100 - s->quality) * 252 + 50) / 100;
    c.qp = quarter_steps / 4;
    c.extended_crf_qindex_offset = quarter_steps % 4;
    c.avif = !!still;
#else
    c.qp = p->qp >= 0 ? (unsigned)p->qp : ((100 - s->quality) * 63 + 50) / 100;
#endif
    c.tile_rows = tile_log2(p->rows);
    c.tile_columns = tile_log2(p->cols);
    c.tune = p->tune;
    e->still = still;
    e->intra = !still && (s->gop == 0 || s->keyint == 1);
    e->low_delay = e->intra || (!still && (s->gop == 1 || (s->gop == 3 && s->keyint)));
    e->high_depth = s->depth == 10;
    c.enc_mode = speed < 0 ? 12 : speed;
#if SVT_AV1_CHECK_VERSION(2, 0, 0) && !SVT_AV1_CHECK_VERSION(3, 0, 0)
    // SVT 2.3 maps M12 to M11, which clips 10-bit low-delay inter frames:
    // a flat 200 -> 320 luma step at quality 85 decodes as 200 -> 298.
    // M10 preserves this step. Leave explicit presets untouched.
    if (speed < 0 && e->high_depth && e->low_delay && !e->intra) c.enc_mode = 10;
#elif SVT_43
    // In 4.3 the same test yields 302 at M8 and above, 320 at M7.
    if (speed < 0 && e->high_depth && e->low_delay && !e->intra) c.enc_mode = 7;
#endif
    if (still) {
        c.frame_rate_numerator = 1;
        c.frame_rate_denominator = 25;
    } else if (s->timescale <= (UINT32_MAX >> 8) &&
               s->timescale <= (uint64_t)240 * s->first_duration &&
               (uint64_t)s->timescale * 256 >= s->first_duration) {
        // SVT 2.x shifts the numerator in 32 bits, then quantizes to 1/256 fps.
        // Keep its default rate hint outside that range. Exact VFR durations
        // are always written into the container by the caller.
        c.frame_rate_numerator = s->timescale;
        c.frame_rate_denominator = s->first_duration;
    }
    if (e->low_delay) {
#if SVT_AV1_CHECK_VERSION(4, 1, 0)
        c.pred_structure = e->intra ? ALL_INTRA : LOW_DELAY;
        if (e->intra) e->low_delay = 0;
#else
        c.pred_structure = 1; // LOW_DELAY, formerly SVT_AV1_PRED_LOW_DELAY_B
#endif
    }
    if (e->intra) c.intra_period_length = 0;
    else if (!still && s->keyint) c.intra_period_length = s->keyint - 1;
    if (svt_av1_enc_set_parameter(e->ctx, &c) != EB_ErrorNone ||
        svt_av1_enc_init(e->ctx) != EB_ErrorNone) {
        svt_av1_enc_deinit_handle(e->ctx);
        free(e);
        return NULL;
    }
    e->width = s->width;
    e->luma_bytes = s->width * s->height * (s->depth == 8 ? 1 : 2);
    return e;
}

void *heif_rs_svt_open(const SequenceConfig *s, SequencePacket *header,
                       int still, int speed, const Av1Parameters *p) {
    (void)header; // av1C is derived from the sequence header in the first packet.
    lock_lifecycle();
    SvtEncoder *e = open_encoder(s, still, speed, p);
    unlock_lifecycle();
    return e;
}

int heif_rs_svt_push(void *handle, const uint8_t *data, size_t size,
                     int64_t index, SequencePacket *out) {
    SvtEncoder *e = handle;
    release_packet(e);
    if (e->finished) return data ? -1 : 0;
    EbBufferHeaderType input = {0};
    input.size = sizeof(input);
    if (data) {
        if (e->flushing || (e->still && e->submitted) ||
            (e->high_depth && (uintptr_t)data % _Alignof(uint16_t)) ||
            size != e->luma_bytes + e->luma_bytes / 2) return -1;
        EbSvtIOFormat io = {0};
        io.luma = (uint8_t *)data;
        io.cb = io.luma + e->luma_bytes;
        io.cr = io.cb + e->luma_bytes / 4;
        io.y_stride = e->width;
        io.cb_stride = io.cr_stride = e->width / 2;
        input.p_buffer = (uint8_t *)&io;
        input.n_filled_len = size;
        // SVT 2.x with intra_period_length == 0 otherwise emits INTRA_ONLY
        // frames, which do not provide an independent random access point.
        input.pic_type = e->intra ? EB_AV1_KEY_PICTURE : EB_AV1_INVALID_PICTURE;
        input.pts = index;
        if (svt_av1_enc_send_picture(e->ctx, &input) != EB_ErrorNone) return -1;
        e->submitted = 1;
        // SVT 4.x AVIF mode can return the image before receiving EOS.
        // The still caller stops on its first packet, so flush first.
        if (e->still) return 0;
    } else if (!e->flushing) {
        e->flushing = 1;
        if (!e->submitted) {
            e->finished = 1;
            return 0;
        }
#if SVT_AV1_CHECK_VERSION(3, 0, 0) && !SVT_43
        // Follow libheif's one-packet LOW_DELAY rule. The tested 2.3 and
        // 4.3 encoders require EOS even after returning the last picture.
        if (e->low_delay) {
            e->finished = 1;
            return 0;
        }
#endif
        input.flags = EB_BUFFERFLAG_EOS;
        if (svt_av1_enc_send_picture(e->ctx, &input) != EB_ErrorNone) return -1;
    }

    EbErrorType status = svt_av1_enc_get_packet(e->ctx, &e->packet, e->flushing);
    if (status == EB_NoErrorEmptyQueue && !e->flushing) return 0;
    if (status != EB_ErrorNone || !e->packet) return -1;
    e->finished = (e->packet->flags & EB_BUFFERFLAG_EOS) != 0;
    if (!e->packet->n_filled_len) return e->finished ? 0 : -1;
    if (!e->packet->p_buffer) return -1;
    out->data = e->packet->p_buffer;
    out->size = e->packet->n_filled_len;
    out->index = e->packet->pts;
    out->sync = e->packet->pic_type == EB_AV1_KEY_PICTURE;
    return 1;
}
