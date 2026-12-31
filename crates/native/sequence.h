// SPDX-License-Identifier: LGPL-3.0-or-later
// Shared by the two sequence bridges. Keep in sync with sequence_encode.rs.
#include <stdint.h>
#include <stdlib.h>

typedef struct {
    uint32_t width, height, depth, chroma;
    uint32_t lossless, quality, threads, keyint;
    uint32_t primaries, transfer, matrix, full_range;
    uint32_t timescale, first_duration, b_frames;
    uint32_t open_gop, b_pyramid;
    // content = 0 preserves the original Rust settings, 1 = pict, 2 = vide.
    uint32_t keyint_min, content, alpha;
    uint32_t gop; // 0 intra, 1 low delay, 2 unrestricted, 3 no profile
    uint32_t min_q, max_q; // libaom sequence quantizer bounds
} SequenceConfig;

// The encoder owns the bytes until its next call. A frame index travels
// through the codec as PTS. Variable durations live in the sample table.
typedef struct {
    const uint8_t *data;
    size_t size;
    int64_t index;
    uint32_t sync;
} SequencePacket;

static int valid_sequence(const SequenceConfig *s) {
    return s && s->width && s->height && s->width <= 65535 && s->height <= 65535 &&
        (uint64_t)s->width * s->height <= 142606336 &&
        (s->depth == 8 || s->depth == 10 || s->depth == 12) && s->chroma <= 3 &&
        s->quality <= 100 && s->threads && s->threads <= 64 &&
        (s->keyint || s->content) && s->keyint <= 1000000 && s->keyint_min <= 1000000 &&
        (!s->keyint || s->keyint_min <= s->keyint) && s->content <= 2 && s->timescale && s->first_duration;
}
