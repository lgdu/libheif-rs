// SPDX-License-Identifier: LGPL-3.0-or-later
#include "sequence.h"
#include "av1_parameters.h"
#include <rav1e/rav1e.h>

typedef struct {
    RaContext *ctx;
    RaPacket *packet;
    size_t stride[2], length[2];
    int sample_bytes, still, submitted, flushing;
} RavEncoder;

const char *heif_rs_rav1e_version(void) {
    return rav1e_version_short();
}

static void release_packet(RavEncoder *e) {
    if (e->packet) {
        // rav1e returns ownership of a frame's opaque tag with its packet.
        free(e->packet->opaque);
        rav1e_packet_unref(e->packet);
        e->packet = NULL;
    }
}

void heif_rs_rav1e_close(void *handle) {
    RavEncoder *e = handle;
    release_packet(e);
    rav1e_context_unref(e->ctx);
    free(e);
}

void *heif_rs_rav1e_open(const SequenceConfig *s, SequencePacket *header,
                         int still, int speed, const Av1Parameters *p) {
    if (!p) p = &default_params;
    (void)header; // av1C is derived from the sequence header in the first packet.
    if (!valid_sequence(s) || s->lossless || speed < -1 || speed > 10 ||
        (!still && (s->width < 16 || s->height < 16))) return NULL;

    // The rav1e C API accepts Rust enums, so reject reserved CICP codes before
    // making the call. Its 0.7 implementation does not validate those values.
    if (!s->primaries || s->primaries == 3 || (s->primaries > 12 && s->primaries != 22) ||
        !s->transfer || s->transfer == 3 || s->transfer > 18 ||
        s->matrix == 3 || s->matrix > 14) return NULL;
    // AV1's implicit sRGB triple has no range or subsampling bits. rav1e
    // asserts if asked to write it for limited-range or subsampled color.
    if (s->chroma && s->matrix == 0 && (s->chroma != 3 ||
        (s->primaries == 1 && s->transfer == 13 && !s->full_range))) return NULL;
    static const RaChromaSampling sampling[] = {
        RA_CHROMA_SAMPLING_CS400, RA_CHROMA_SAMPLING_CS420,
        RA_CHROMA_SAMPLING_CS422, RA_CHROMA_SAMPLING_CS444
    };
    RaConfig *c = rav1e_config_default();
    if (!c) return NULL;
    rav1e_config_set_time_base(c, still ? (RaRational){1, 25} :
                                           (RaRational){s->first_duration, s->timescale});
    // The plugin leaves the corresponding tile option unset for a count of 1.
    int bad = rav1e_config_set_pixel_format(c, s->depth, sampling[s->chroma],
                  s->chroma > 1 ? RA_CHROMA_SAMPLE_POSITION_COLOCATED : RA_CHROMA_SAMPLE_POSITION_UNKNOWN,
                  s->full_range ? RA_PIXEL_RANGE_FULL : RA_PIXEL_RANGE_LIMITED) ||
              rav1e_config_set_color_description(c, s->matrix, s->primaries, s->transfer) ||
              rav1e_config_parse_int(c, "width", s->width) ||
              rav1e_config_parse_int(c, "height", s->height) ||
              rav1e_config_parse_int(c, "threads", s->threads) ||
              rav1e_config_parse_int(c, "min_quantizer", p->min_q) ||
              rav1e_config_parse_int(c, "quantizer", ((100 - s->quality) * 255 + 50) / 100) ||
              (p->rows != 1 && rav1e_config_parse_int(c, "tile_rows", p->rows)) ||
              (p->cols != 1 && rav1e_config_parse_int(c, "tile_cols", p->cols)) ||
              rav1e_config_parse_int(c, "speed", speed < 0 ? 8 : speed) ||
              (still && rav1e_config_parse(c, "still_picture", "true")) ||
              (!still && s->keyint && rav1e_config_parse_int(c, "key_frame_interval", s->keyint)) ||
              (!still && s->keyint_min && rav1e_config_parse_int(c, "min_key_frame_interval", s->keyint_min));
    RaContext *ctx = bad ? NULL : rav1e_context_new(c);
    rav1e_config_unref(c);
    if (!ctx) return NULL;
    RavEncoder *e = calloc(1, sizeof(*e));
    if (!e) {
        rav1e_context_unref(ctx);
        return NULL;
    }
    e->ctx = ctx;
    e->still = still;
    e->sample_bytes = s->depth > 8 ? 2 : 1;
    e->stride[0] = s->width * e->sample_bytes;
    e->length[0] = e->stride[0] * s->height;
    if (s->chroma) {
        unsigned cw = s->chroma == 3 ? s->width : (s->width + 1) / 2;
        unsigned ch = s->chroma == 1 ? (s->height + 1) / 2 : s->height;
        e->stride[1] = cw * e->sample_bytes;
        e->length[1] = e->stride[1] * ch;
    }
    return e;
}

// Return one temporal unit per call. A non-show frame advances the codec
// but has no separate sample. Flush exactly once before draining the queue.
int heif_rs_rav1e_push(void *handle, const uint8_t *data, size_t size,
                       int64_t index, SequencePacket *out) {
    RavEncoder *e = handle;
    release_packet(e);
    if (data) {
        if (e->flushing || (e->still && e->submitted) ||
            size != e->length[0] + 2 * e->length[1]) return -1;
        RaFrame *f = rav1e_frame_new(e->ctx);
        if (!f) return -1;
        int64_t *tag = malloc(sizeof(*tag));
        if (!tag) {
            rav1e_frame_unref(f);
            return -1;
        }
        *tag = index;
        rav1e_frame_set_opaque(f, tag, free);
        int planes = e->length[1] ? 3 : 1;
        for (int i = 0; i < planes; ++i) {
            size_t len = e->length[i != 0];
            rav1e_frame_fill_plane(f, i, data, len, e->stride[i != 0], e->sample_bytes);
            data += len;
        }
        RaEncoderStatus status = rav1e_send_frame(e->ctx, f);
        rav1e_frame_unref(f);
        if (status != RA_ENCODER_STATUS_SUCCESS) return -1;
        e->submitted = 1;
    } else if (!e->flushing) {
        e->flushing = 1;
        if (!e->submitted) return 0;
        if (rav1e_send_frame(e->ctx, NULL) != RA_ENCODER_STATUS_SUCCESS) return -1;
    }

    RaEncoderStatus status;
    do {
        status = rav1e_receive_packet(e->ctx, &e->packet);
    } while (status == RA_ENCODER_STATUS_ENCODED);
    if (status == RA_ENCODER_STATUS_NEED_MORE_DATA) return e->flushing ? -1 : 0;
    if (status == RA_ENCODER_STATUS_LIMIT_REACHED && e->flushing) return 0;
    if (status != RA_ENCODER_STATUS_SUCCESS || !e->packet || !e->packet->data ||
        !e->packet->len || !e->packet->opaque) return -1;
    out->data = e->packet->data;
    out->size = e->packet->len;
    out->index = *(int64_t *)e->packet->opaque;
    out->sync = e->packet->frame_type == RA_FRAME_TYPE_KEY;
    return 1;
}
