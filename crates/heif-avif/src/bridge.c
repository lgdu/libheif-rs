// SPDX-License-Identifier: LGPL-3.0-or-later
// Keep dav1d's version-dependent public structs on the C stack. The Rust
// callback finishes before either the picture or borrowed packet is released.
#define _POSIX_C_SOURCE 200809L
#include <dav1d/dav1d.h>
#include <dav1d/version.h>
#include <errno.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>
#include "timing.h"

#define STRINGIFY_VALUE(x) #x
#define STRINGIFY(x) STRINGIFY_VALUE(x)
const char *heif_rs_dav1d_api_version(void) {
    return STRINGIFY(DAV1D_API_VERSION_MAJOR) "." STRINGIFY(DAV1D_API_VERSION_MINOR)
           "." STRINGIFY(DAV1D_API_VERSION_PATCH);
}

typedef struct {
    const uint8_t *planes[3];
    ptrdiff_t stride[2];
    int width, height, depth, profile, spatial_id, layout, chroma_position;
    int primaries, transfer, matrix, full_range;
} Frame;

static void borrowed(const uint8_t *data, void *cookie) {
    (void)data;
    (void)cookie;
}

// Return only sequence metadata. No decoder or picture allocation.
int heif_rs_av1_signal(const uint8_t *bytes, size_t size, uint16_t out[4]) {
    Dav1dSequenceHeader seq;
    if (dav1d_parse_sequence_header(&seq, bytes, size)) return 0;
    out[0] = seq.pri;
    out[1] = seq.trc;
    out[2] = seq.mtrx;
    out[3] = seq.color_range;
    return 1;
}

// Read the actual operating point. Alternative encoders can emit a full
// header even for a still, with timing or decoder-model fields before it.
int heif_rs_av1_encoder_config(const uint8_t *bytes, size_t size, unsigned width,
                                unsigned height, int depth, int chroma, uint8_t out[4]) {
    Dav1dSequenceHeader s;
    if (dav1d_parse_sequence_header(&s, bytes, size) || !s.num_operating_points ||
        (unsigned)s.max_width != width || (unsigned)s.max_height != height ||
        (int)s.layout != chroma || 8 + 2 * s.hbd != depth) return 0;
    out[0] = 0x81;
    out[1] = s.profile << 5;
    // dav1d 1.5.1 reports major level 0 for a reduced level 2.0 still.
    // In that case the caller reads seq_level_idx directly from the OBU.
    if (!s.reduced_still_picture_header) {
        int major = s.operating_points[0].major_level;
        if (major < 2 || major > 9) return 0;
        out[1] |= ((major - 2) << 2) | s.operating_points[0].minor_level;
    }
    out[2] = (s.operating_points[0].tier << 7) | ((depth > 8) << 6) |
             ((depth == 12) << 5) | (s.monochrome << 4) | (s.ss_hor << 3) |
             (s.ss_ver << 2) | (chroma == 1 ? s.chr : 0);
    out[3] = 0;
    return s.reduced_still_picture_header ? 2 : 1;
}

// Check the configuration OBU in isolation, without relying on dav1d's
// preference for the last sequence header in a complete packet.
int heif_rs_still_422p12(const uint8_t *bytes, size_t size, unsigned width, unsigned height) {
    Dav1dSequenceHeader seq;
    return !dav1d_parse_sequence_header(&seq, bytes, size) &&
           seq.still_picture && seq.reduced_still_picture_header &&
           seq.profile == 2 && seq.hbd == 2 && !seq.monochrome &&
           seq.layout == DAV1D_PIXEL_LAYOUT_I422 && seq.ss_hor && !seq.ss_ver &&
           (unsigned)seq.max_width == width && (unsigned)seq.max_height == height;
}

// Confirm the first in-band sequence header before repairing libheif's
// provisional monochrome track flags. Per-picture checks still apply.
int heif_rs_sequence_mono(const uint8_t *bytes, size_t size, unsigned width, unsigned height,
                          int profile, int depth) {
    Dav1dSequenceHeader seq;
    return !dav1d_parse_sequence_header(&seq, bytes, size) &&
           !seq.still_picture && seq.profile == profile && 8 + 2*seq.hbd == depth &&
           seq.monochrome && seq.layout == DAV1D_PIXEL_LAYOUT_I400 && seq.ss_hor && seq.ss_ver &&
           (unsigned)seq.max_width == width && (unsigned)seq.max_height == height;
}

// Full sequence headers may leave still_picture unset. A progressive
// image can use inter prediction from a lower spatial layer in the same
// temporal unit. Ordinary still decoding requires the highest layer.
// Only a validated a1lx prefix may request an earlier spatial frame.
static int image_frame(const Dav1dPicture *picture, uint8_t op, int prefix_layer) {
    const Dav1dFrameHeader *hdr = picture->frame_hdr;
    if (!hdr || !hdr->show_frame || hdr->show_existing_frame ||
        hdr->temporal_id != 0 || (unsigned)hdr->spatial_id >= 4) return 0;
    if (op >= picture->seq_hdr->num_operating_points) return 0;
    if (prefix_layer >= 0 && hdr->spatial_id != prefix_layer) return 0;
    const unsigned idc = picture->seq_hdr->operating_points[op].idc;
    if (!idc) return !op && hdr->frame_type == DAV1D_FRAME_TYPE_KEY && hdr->spatial_id == 0;
    // One temporal layer, contiguous spatial layers through spatial_id.
    const unsigned through = (2u << hdr->spatial_id) - 1;
    if ((idc & 255) != 1) return 0;
    if ((idc >> 8) != through &&
        !(prefix_layer >= 0 && picture->seq_hdr->num_operating_points == 1 &&
          ((idc >> 8) & through) == through)) return 0;
    return hdr->frame_type == DAV1D_FRAME_TYPE_KEY ||
           (hdr->frame_type == DAV1D_FRAME_TYPE_INTER && hdr->spatial_id > 0);
}

// Return a layout code independent of dav1d's enum values. The AV1
// sequence flags and the decoded picture must agree before Rust sees rows.
static int picture_layout(const Dav1dPicture *picture) {
    const Dav1dSequenceHeader *seq = picture->seq_hdr;
    if (!seq || !picture->frame_hdr || seq->layout != picture->p.layout ||
        seq->hbd > 2 || picture->p.bpc != 8 + 2 * seq->hbd ||
        seq->monochrome != (picture->p.layout == DAV1D_PIXEL_LAYOUT_I400)) {
        return 0;
    }
    // dav1d's hbd is 0, 1 or 2 for 8, 10 or 12 bits. Profile 2 covers
    // every 12-bit layout and all 4:2:2 pictures.
    const int twelve_bit = seq->hbd == 2;
    switch (picture->p.layout) {
    case DAV1D_PIXEL_LAYOUT_I400:
        return (seq->profile == 2 || (!twelve_bit && seq->profile == 0)) &&
               seq->ss_hor && seq->ss_ver ? 400 : 0;
    case DAV1D_PIXEL_LAYOUT_I420:
        return seq->profile == (twelve_bit ? 2 : 0) && seq->ss_hor && seq->ss_ver ? 420 : 0;
    case DAV1D_PIXEL_LAYOUT_I422:
        return seq->profile == 2 && seq->ss_hor && !seq->ss_ver ? 422 : 0;
    case DAV1D_PIXEL_LAYOUT_I444:
        return seq->profile == (twelve_bit ? 2 : 1) && !seq->ss_hor && !seq->ss_ver ? 444 : 0;
    default:
        return 0;
    }
}

// Optional backing for one 4:2:0 or 4:4:4 still. Rust owns and sizes all three
// regions before entering dav1d. Only the codec writes to them until close.
typedef struct {
    uint8_t *planes[3];
    ptrdiff_t stride[2];
    int width, height, depth, used;
    uint64_t callback_ns;
    int timed, chroma;
} Target;

static int supply(Dav1dPicture *pic, void *cookie) {
    Target *t = cookie;
#ifdef HEIF_BENCH
    const uint64_t start = t->timed ? now() : 0;
#endif
    int result = DAV1D_ERR(ENOMEM);
    const int layout_ok = (t->chroma == 420 && pic->p.layout == DAV1D_PIXEL_LAYOUT_I420) ||
                          (t->chroma == 444 && pic->p.layout == DAV1D_PIXEL_LAYOUT_I444);
    if (!t->used && layout_ok &&
        pic->p.w == t->width && pic->p.h == t->height && pic->p.bpc == t->depth) {
        for (int c = 0; c < 3; ++c) pic->data[c] = t->planes[c];
        pic->stride[0] = t->stride[0];
        pic->stride[1] = t->stride[1];
        pic->allocator_data = t;
        t->used = 1;
        result = 0;
    } else {
        // A second surface (e.g. film grain) must not alias the first.
        t->used = -1;
    }
#ifdef HEIF_BENCH
    if (t->timed) t->callback_ns += now() - start;
#endif
    return result;
}

static void retained(Dav1dPicture *picture, void *cookie) {
    (void)picture;
    (void)cookie;
}

static void visit_picture(const Dav1dPicture *picture, int layout,
                          void (*visit)(void *, const Frame *), void *state) {
    const Dav1dSequenceHeader *seq = picture->seq_hdr;
    const Frame frame = {
        {picture->data[0], layout == 400 ? NULL : picture->data[1],
         layout == 400 ? NULL : picture->data[2]},
        {picture->stride[0], layout == 400 ? 0 : picture->stride[1]},
        picture->p.w, picture->p.h, picture->p.bpc, seq->profile,
        picture->frame_hdr->spatial_id, layout, seq->chr,
        seq->pri, seq->trc, seq->mtrx, seq->color_range
    };
    visit(state, &frame);
}

int heif_rs_frame(const uint8_t *bytes, size_t size, int threads, unsigned limit,
                  uint8_t op, int prefix_layer, void (*visit)(void *, const Frame *), void *state,
                  Timing *timing, Target *target) {
    (void)timing;
    Dav1dSettings settings;
    Dav1dContext *ctx = NULL;
    Dav1dData packet = {0};
    Dav1dPicture picture = {0};
    int status;
    NATIVE(dav1d_default_settings(&settings));
    settings.n_threads = threads;
    // Each context receives just one still picture. Keep within-frame
    // parallelism without allocating extra frame-thread buffers.
    settings.max_frame_delay = 1;
    settings.all_layers = 0;
    if (op) {
        // dav1d may silently fall back to point zero for an absent index.
        // Check before opening and recheck the actual picture in image_frame.
        Dav1dSequenceHeader seq;
        NATIVE(status = dav1d_parse_sequence_header(&seq, bytes, size));
        if (status < 0 || op >= seq.num_operating_points ||
            !seq.operating_points[op].idc) return 2;
        settings.operating_point = op;
    }
    settings.frame_size_limit = limit;
    if (target) {
        _Static_assert(DAV1D_PICTURE_ALIGNMENT == 64, "Unexpected dav1d picture alignment");
        settings.allocator = (Dav1dPicAllocator){target, supply, retained};
    }
    NATIVE(status = dav1d_open(&ctx, &settings));
    if (status < 0) return -1;
    NATIVE(status = dav1d_data_wrap(&packet, bytes, size, borrowed, NULL));
    if (status < 0) goto close;
    // One complete still-picture packet is submitted to a fresh decoder.
    NATIVE(status = dav1d_send_data(ctx, &packet));
    if (status < 0) {
        NATIVE(dav1d_data_unref(&packet));
        goto close;
    }
    NATIVE(status = dav1d_get_picture(ctx, &picture));
    // A threaded decoder may keep the only frame buffered until EOF.
    if (status == DAV1D_ERR(EAGAIN)) {
        NATIVE(status = dav1d_get_picture(ctx, &picture));
    }
    if (status < 0) goto close;
    int layout = picture_layout(&picture);
    if (layout && !image_frame(&picture, op, prefix_layer)) layout = 0;
    // Even a packet starting with a still sequence could include a second
    // displayable frame. Drain before handing any pixels to the visitor.
    if (layout) {
        Dav1dPicture extra = {0};
        int next;
        NATIVE(next = dav1d_get_picture(ctx, &extra));
        if (next != DAV1D_ERR(EAGAIN)) {
            if (!next) {
                NATIVE(dav1d_picture_unref(&extra));
            }
            status = next < 0 ? -1 : 1;
            goto release;
        }
    }
    if (target && (target->used != 1 || picture.allocator_data != target ||
                   picture.stride[0] != target->stride[0] ||
                   picture.stride[1] != target->stride[1] ||
                   picture.data[0] != target->planes[0] ||
                   picture.data[1] != target->planes[1] ||
                   picture.data[2] != target->planes[2])) {
        target->used = -1;
        status = -1;
    } else if (layout) {
        // get_picture transferred a reference to us. After draining the
        // still, release decoder scratch space and workers before allocating
        // RGB. Keep caller-supplied surfaces on their original lifetime.
        if (!target) {
            NATIVE(dav1d_close(&ctx));
        }
        visit_picture(&picture, layout, visit, state);
    } else {
        status = 1;
    }
release:
    NATIVE(dav1d_picture_unref(&picture));
close:
    if (ctx) {
        NATIVE(dav1d_close(&ctx));
    }
#ifdef HEIF_BENCH
    // Leave allocation callback work in library self time.
    if (timing && target) {
        if (target->callback_ns > timing->ns) return -1;
        timing->ns -= target->callback_ns;
    }
#endif
    return status;
}

#ifdef HEIF_BENCH
// CPU consumption of the isolated worker. Native Timing spans above
// use CLOCK_MONOTONIC instead, for a wall-time breakdown.
uint64_t heif_rs_process_ns(void) {
#ifdef CLOCK_PROCESS_CPUTIME_ID
    struct timespec ts;
    if (!clock_gettime(CLOCK_PROCESS_CPUTIME_ID, &ts))
        return (uint64_t)ts.tv_sec * 1000000000ULL + ts.tv_nsec;
#endif
    return 0;
}
#endif

// Each visual track keeps its own references between packets.
Dav1dContext *heif_rs_sequence_open(int threads, unsigned limit, int delay) {
    Dav1dSettings settings;
    dav1d_default_settings(&settings);
    settings.n_threads = threads;
    settings.max_frame_delay = delay;
    settings.all_layers = 0;
    settings.frame_size_limit = limit;
    Dav1dContext *ctx = NULL;
    return dav1d_open(&ctx, &settings) < 0 ? NULL : ctx;
}

void heif_rs_sequence_close(Dav1dContext *ctx) {
    dav1d_close(&ctx);
}

// Return 1 on backpressure. Rust retains the original slices until a
// successful submission and will retry after reading a picture.
int heif_rs_sequence_send(Dav1dContext *ctx, const uint8_t *prefix, size_t prefix_size,
                          const uint8_t *bytes, size_t size, int64_t index) {
    // dav1d can retain compressed input after this call. Give it an owned
    // packet, including any config OBUs only on the first temporal unit.
    Dav1dData packet = {0};
    if (!size || size > SIZE_MAX - prefix_size) return -1;
    uint8_t *dst = dav1d_data_create(&packet, prefix_size + size);
    if (!dst) return -1;
    if (prefix_size) memcpy(dst, prefix, prefix_size);
    memcpy(dst + prefix_size, bytes, size);
    packet.m.timestamp = index;
    int status = dav1d_send_data(ctx, &packet);
    if (status < 0) dav1d_data_unref(&packet);
    return status == DAV1D_ERR(EAGAIN) ? 1 : status;
}

// An initial EAGAIN can switch dav1d to draining mode. Only retry it
// when the caller cannot feed more input in this window.
static int receive(Dav1dContext *ctx, Dav1dPicture *picture, int drain) {
    int status = dav1d_get_picture(ctx, picture);
    if (drain && status == DAV1D_ERR(EAGAIN)) status = dav1d_get_picture(ctx, picture);
    return status;
}

int heif_rs_sequence_receive(Dav1dContext *ctx, int64_t index, int restart, int drain,
                             int last, void (*visit)(void *, const Frame *), void *state) {
    Dav1dPicture picture = {0};
    int status = receive(ctx, &picture, drain);
    if (status == DAV1D_ERR(EAGAIN)) return 5;
    if (status < 0) return -1;
    const int layout = picture_layout(&picture);
    // Check for extra output at the end of each run and after every
    // sample in single-frame mode. Never drain away other queued samples.
    if (last) {
        Dav1dPicture extra = {0};
        int next = receive(ctx, &extra, 1);
        if (!next) {
            dav1d_picture_unref(&extra);
            status = 3;
        } else if (next != DAV1D_ERR(EAGAIN)) {
            status = -1;
        }
    }
    if (status) {
        dav1d_picture_unref(&picture);
        return status;
    }
    if (picture.m.timestamp != index) {
        status = 4;
    } else if (!layout || picture.frame_hdr->spatial_id != 0) {
        status = 1;
    } else if (restart && (picture.frame_hdr->frame_type != DAV1D_FRAME_TYPE_KEY ||
                           picture.frame_hdr->show_existing_frame)) {
        // A nonzero stss entry alone is insufficient to start fresh.
        status = 6;
    } else {
        visit_picture(&picture, layout, visit, state);
    }
    dav1d_picture_unref(&picture);
    return status;
}

// Decode every admitted spatial layer of each temporal unit. The Rust
// index identifies the final picture to publish. Keep references in dav1d and pass
// just the requested frame to Rust. Validate and drain the whole packet
// before publishing success, including pictures after the requested one.
int heif_rs_temporal_frame(const uint8_t *bytes, size_t size, int threads, unsigned limit,
                           uint8_t op, const uint8_t *layers, size_t count, size_t target,
                           void (*visit)(void *, const Frame *), void *state) {
    Dav1dSequenceHeader seq;
    if (dav1d_parse_sequence_header(&seq, bytes, size) < 0 ||
        op >= seq.num_operating_points || target >= count) return 2;
    Dav1dSettings settings;
    dav1d_default_settings(&settings);
    settings.n_threads = threads;
    settings.max_frame_delay = 1;
    settings.operating_point = op;
    settings.all_layers = 1;
    settings.frame_size_limit = limit;
    int widths[4] = {0}, heights[4] = {0};
    Dav1dContext *ctx = NULL;
    if (dav1d_open(&ctx, &settings) < 0) return -1;
    Dav1dData data = {0};
    int status = dav1d_data_wrap(&data, bytes, size, borrowed, NULL);
    if (status < 0) goto close;
    status = dav1d_send_data(ctx, &data);
    if (status < 0) {
        dav1d_data_unref(&data);
        goto close;
    }
    for (size_t i = 0; ; ++i) {
        Dav1dPicture picture = {0};
        status = receive(ctx, &picture, 1);
        if (status == DAV1D_ERR(EAGAIN)) {
            status = i == count ? 0 : 1;
            break;
        }
        if (status < 0) break;
        const int layout = picture_layout(&picture);
        const Dav1dFrameHeader *header = picture.frame_hdr;
        const unsigned sid = header->spatial_id;
        if (i >= count || !layout || sid >= 4 || sid != ((layers[i] >> 3) & 3u) ||
            header->temporal_id != (layers[i] >> 5) || !header->show_frame || header->show_existing_frame ||
            (!i && header->frame_type != DAV1D_FRAME_TYPE_KEY) ||
            picture.p.w > seq.max_width || picture.p.h > seq.max_height ||
            (widths[sid] && (picture.p.w != widths[sid] || picture.p.h != heights[sid])) ||
            op >= picture.seq_hdr->num_operating_points ||
            picture.seq_hdr->operating_points[op].idc != seq.operating_points[op].idc) {
            status = 1;
        } else {
            widths[sid] = picture.p.w;
            heights[sid] = picture.p.h;
            if (i == target) visit_picture(&picture, layout, visit, state);
        }
        dav1d_picture_unref(&picture);
        if (status) break;
    }
close:
    dav1d_close(&ctx);
    return status;
}
