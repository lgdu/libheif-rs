// SPDX-License-Identifier: LGPL-3.0-or-later
// Optional Kvazaar backend. Rust owns the sample table and the hvcC box.
#include "sequence.h"
#include <kvazaar.h>
#include <stdatomic.h>
#include <string.h>

#ifndef HEIF_KVZ_VERSION
#define HEIF_KVZ_VERSION "unknown"
#endif

const char *heif_rs_kvazaar_version(void) {
    return HEIF_KVZ_VERSION;
}

// The Kvazaar API permits only one encoder at a time (global strategies).
// A caller may already hold an encoder on this thread, so never wait here.
static atomic_flag busy = ATOMIC_FLAG_INIT;

typedef struct {
    const kvz_api *api;
    kvz_encoder *encoder;
    uint32_t width, height, chroma;
    uint8_t *buffer;
    size_t capacity;
} Kvz;

void heif_rs_kvazaar_close(void *ctx) {
    Kvz *k = ctx;
    if (!k) return;
    if (k->encoder) k->api->encoder_close(k->encoder);
    free(k->buffer);
    free(k);
    atomic_flag_clear(&busy);
}

// Kvazaar produces a linked list of Annex B chunks. Prefixes may straddle
// chunk boundaries. Flatten the data, then replace start codes with 4-byte
// lengths, keeping a little room for the shorter (3-byte) prefixes.
// A header has three units. A picture has one slice and optional SEI.
static int packet(Kvz *k, const kvz_data_chunk *chunk, size_t size, SequencePacket *out) {
    const size_t spare = 8;
    if (size < 6 || size > (256u << 20) - spare) return -1;
    if (size + spare > k->capacity) {
        uint8_t *next = realloc(k->buffer, size + spare);
        if (!next) return -1;
        k->buffer = next;
        k->capacity = size + spare;
    }
    uint8_t *src = k->buffer + spare;
    size_t copied = 0;
    for (; chunk; chunk = chunk->next) {
        if (chunk->len > sizeof(chunk->data) || chunk->len > size - copied) return -1;
        memcpy(src + copied, chunk->data, chunk->len);
        copied += chunk->len;
    }
    if (copied != size) return -1;

    size_t i = 0, n = 0;
    out->sync = 0;
    while (i < size) {
        if (size - i >= 4 && !memcmp(src + i, "\0\0\0\1", 4)) i += 4;
        else if (size - i >= 3 && !memcmp(src + i, "\0\0\1", 3)) i += 3;
        else return -1;
        if (n + 4 > spare + i) return -1;
        size_t end = i;
        while (end + 3 <= size && (src[end] || src[end + 1] || src[end + 2] != 1)) ++end;
        if (end + 3 > size) end = size;
        else if (end > i && !src[end - 1]) --end;
        size_t length = end - i;
        if (length < 3) return -1;
        unsigned type = (src[i] >> 1) & 63;
        if (type == KVZ_NAL_IDR_W_RADL || type == KVZ_NAL_IDR_N_LP || type == KVZ_NAL_CRA_NUT)
            out->sync = 1;
        for (int shift = 24; shift >= 0; shift -= 8)
            k->buffer[n++] = (uint8_t)(length >> shift);
        memmove(k->buffer + n, src + i, length);
        n += length;
        i = end;
    }
    out->data = k->buffer;
    out->size = n;
    return 1;
}

void *heif_rs_kvazaar_open(const SequenceConfig *s, SequencePacket *header, int still, int speed) {
    if (!valid_sequence(s) || !header || speed != -1 || KVZ_BIT_DEPTH != 8 ||
        s->depth != 8 || s->chroma > 1 || (s->width | s->height) & 7 ||
        s->open_gop || s->b_pyramid || s->b_frames ||
        s->timescale > INT32_MAX || s->first_duration > INT32_MAX) return NULL;
    Kvz *k = calloc(1, sizeof(*k));
    if (!k) return NULL;
    if (atomic_flag_test_and_set(&busy)) {
        free(k);
        return NULL;
    }
    k->width = s->width;
    k->height = s->height;
    k->chroma = s->chroma;
    k->api = kvz_api_get(8);
    if (!k->api) goto error;
    kvz_config *cfg = k->api->config_alloc();
    if (!cfg) goto error;
    if (k->api->config_init(cfg) &&
        k->api->config_parse(cfg, "input-format", s->chroma ? "P420" : "P400")) {
        cfg->enable_logging_output = 0;
        cfg->width = (int32_t)s->width;
        cfg->height = (int32_t)s->height;
        cfg->threads = (int32_t)s->threads - 1;
        // Overlapping wavefronts retain extra frames even with no workers.
        if (still || !cfg->threads) cfg->owf = 0;
        cfg->vps_period = -1; // hvc1 stores all parameter sets out of band.
        cfg->qp = ((100 - s->quality) * 51 + 50) / 100;
        cfg->lossless = s->lossless != 0;
        cfg->vui.fullrange = s->full_range != 0;
        if (!s->alpha) {
            cfg->vui.colorprim = s->primaries;
            cfg->vui.transfer = s->transfer;
            cfg->vui.colormatrix = s->matrix;
        }
        // Match the libheif Kvazaar plugin's nominal timing for stills.
        // Sequence samples carry their actual durations in the track.
        cfg->framerate_num = still ? 1 : (int32_t)s->timescale;
        cfg->framerate_denom = still ? 25 : (int32_t)s->first_duration;
        if (!still) {
            if (s->keyint) cfg->intra_period = (int32_t)s->keyint;
            if (s->keyint != 1) cfg->gop_lowdelay = 1;
        }
        k->encoder = k->api->encoder_open(cfg);
    }
    k->api->config_destroy(cfg);
    if (!k->encoder) goto error;

    kvz_data_chunk *chunks = NULL;
    uint32_t size = 0;
    int ok = k->api->encoder_headers(k->encoder, &chunks, &size) &&
             packet(k, chunks, size, header) == 1;
    k->api->chunk_free(chunks);
    if (ok) return k;
error:
    heif_rs_kvazaar_close(k);
    return NULL;
}

int heif_rs_kvazaar_push(void *ctx, const uint8_t *data, size_t len,
                          int64_t index, SequencePacket *out) {
    Kvz *k = ctx;
    kvz_picture *input = NULL;
    if (data) {
        size_t y = (size_t)k->width * k->height;
        if (len != y + (k->chroma ? y / 2 : 0)) return -1;
        input = k->api->picture_alloc_csp(k->chroma ? KVZ_CSP_420 : KVZ_CSP_400,
                                         (int32_t)k->width, (int32_t)k->height);
        if (!input) return -1;
        // The encoder can retain its input pictures during frame threading.
        input->pts = index;
        for (int p = 0; p < (k->chroma ? 3 : 1); ++p) {
            int shift = p != 0;
            size_t width = k->width >> shift, height = k->height >> shift;
            size_t stride = input->stride >> shift;
            for (size_t j = 0; j < height; ++j) {
                memcpy(input->data[p] + j * stride, data, width);
                data += width;
            }
        }
    }
    kvz_picture *original = NULL;
    kvz_data_chunk *chunks = NULL;
    uint32_t size = 0;
    int ok = k->api->encoder_encode(k->encoder, input, &chunks, &size, NULL, &original, NULL);
    k->api->picture_free(input);
    int result = -1;
    if (ok && original && chunks) {
        out->index = original->pts;
        result = packet(k, chunks, size, out);
    } else if (ok && !original && !chunks && !size) {
        result = 0;
    }
    k->api->picture_free(original);
    k->api->chunk_free(chunks);
    return result;
}
