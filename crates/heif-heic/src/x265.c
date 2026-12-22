// SPDX-License-Identifier: LGPL-3.0-or-later
// Settings follow libheif v1.23.7's encoder_x265.cc (Copyright 2017 Dirk
// Farin) and the pinned benchmark. No libheif linkage or frame copies here.
#define _POSIX_C_SOURCE 200809L
#include <stdio.h>
#include <x265.h>
#include "timing.h"

typedef struct {
    const uint8_t *data;
    size_t size;
} Nal;

typedef void (*Packet)(void *, const Nal *, size_t);

#ifdef HEIF_BENCH
const char *heif_rs_x265_version(void) {
    const x265_api *api = x265_api_get(8);
    return api && api->version_str ? api->version_str : "unknown";
}
#endif

// The encoder owns these payloads only until its next encode or close.
// Convert Annex B to borrowed NALs, then finish the Rust mux synchronously.
static int emit(const x265_nal *nals, uint32_t count, Packet packet, void *output) {
    // A single still normally has VPS, SPS, PPS and one IDR slice.
    Nal units[64];
    if (!nals || count > sizeof(units) / sizeof(units[0])) return -1;
    size_t used = 0;
    for (uint32_t i = 0; i < count; ++i) {
        const uint8_t *data = nals[i].payload;
        size_t size = nals[i].sizeBytes;
        if (!data || size < 5 || size > (256u << 20)) return -1;
        size_t prefix = 0;
        while (prefix < size && !data[prefix]) ++prefix;
        if (prefix < 2 || size - prefix < 3 || data[prefix] != 1) return -1;
        data += prefix + 1;
        size -= prefix + 1;
        // Match upstream's exclusion of unregistered user-data SEI.
        if (size >= 3 && data[0] == 0x4e && data[2] == 5) continue;
        units[used++] = (Nal){data, size};
    }
    if (!used) return -1;
    packet(output, units, used);
    return 0;
}

int heif_rs_x265(uint8_t *pixels, size_t size, unsigned w, unsigned h, unsigned quality,
                 unsigned threads, Packet packet, void *output, Timing *timing) {
    (void)timing;
    if (!pixels || !packet || !w || !h || w > 65535 || h > 65535 ||
        quality > 100 || threads < 1 || threads > 64) return -1;
    // Rust replicates the last visible row and column in each plane.
    unsigned width = w < 64 ? 64 : (w + 1u) & ~1u;
    unsigned height = h < 64 ? 64 : (h + 1u) & ~1u;
    if ((uint64_t)width * height > 142606336) return -1;
    size_t luma = (size_t)width * height;
    if (size != luma + luma / 2) return -1;

    // libheif chooses CTU from the visible dimensions, before padding.
    // x265 2.5 release notes, Encoder enhancements #4, document per-instance
    // CU sizes despite the older warning still present in x265.h. Use this
    // from the tested 3.5 ABI onwards. Never call process-wide x265_cleanup.
    const char *ctu = "64";
#if X265_BUILD >= 199
    unsigned shorter = w < h ? w : h;
    if (shorter < 64) ctu = shorter < 32 ? "16" : "32";
#endif

    const x265_api *api;
    NATIVE(api = x265_api_get(8));
    if (!api || api->bit_depth != 8 || api->sizeof_param != sizeof(x265_param) ||
        api->sizeof_picture != sizeof(x265_picture)) return -1;
    x265_param *p;
    NATIVE(p = api->param_alloc());
    if (!p) return -1;
    x265_encoder *encoder = NULL;
    x265_picture *pic = NULL;
    int status = -1, error;
    NATIVE(error = api->param_default_preset(p, "medium", "ssim"));
    if (error) goto done;
    NATIVE(error = api->param_apply_profile(p, "mainstillpicture"));
    if (error) goto done;
    p->totalFrames = 1;
    p->internalCsp = X265_CSP_I420;
    p->internalBitDepth = 8;
    p->sourceWidth = (int)width;
    p->sourceHeight = (int)height;
    p->fpsNum = 1;
    p->fpsDenom = 25;
    p->logLevel = X265_LOG_NONE;
    p->rc.rfConstant = (100 - quality) / 2.0;
    char pools[8] = "none";
    if (threads > 1) snprintf(pools, sizeof(pools), "%u", threads - 1);
    const char *settings[][2] = {
        {"info", "0"}, {"limit-modes", "0"}, {"limit-refs", "0"}, {"ctu", ctu},
        {"rskip", "0"}, {"rect", "1"}, {"amp", "1"}, {"aq-mode", "1"},
        {"psy-rd", "1.0"}, {"psy-rdoq", "1.0"}, {"range", "full"}, {"colorprim", "1"},
        {"transfer", "13"}, {"colormatrix", "6"}, {"tu-intra-depth", "2"},
        {"frame-threads", "1"}, {"pools", pools},
    };
    for (size_t i = 0; i < sizeof(settings) / sizeof(settings[0]); ++i) {
        NATIVE(error = api->param_parse(p, settings[i][0], settings[i][1]));
        if (error) goto done;
    }
    NATIVE(encoder = api->encoder_open(p));
    if (!encoder) goto done;
    NATIVE(pic = api->picture_alloc());
    if (!pic) goto done;
    NATIVE(api->picture_init(p, pic));
    pic->bitDepth = 8;
    pic->planes[0] = pixels;
    pic->planes[1] = pixels + luma;
    pic->planes[2] = pixels + luma + luma / 4;
    pic->stride[0] = (int)width;
    pic->stride[1] = pic->stride[2] = (int)width / 2;

    // One picture in, at most one delayed picture on flush. No callback
    // runs inside a native timing interval.
    int produced = 0;
    for (int flush = 0; flush <= 1; ++flush) {
        x265_nal *nals = NULL;
        uint32_t count = 0;
        int frames;
        NATIVE(frames = api->encoder_encode(encoder, &nals, &count, flush ? NULL : pic, NULL));
        if (!frames && !count) continue;
        if (frames != 1 || produced || emit(nals, count, packet, output)) goto done;
        produced = 1;
    }
    if (produced) status = 0;
done:
    if (pic) NATIVE(api->picture_free(pic));
    if (encoder) NATIVE(api->encoder_close(encoder));
    NATIVE(api->param_free(p));
    return status;
}
