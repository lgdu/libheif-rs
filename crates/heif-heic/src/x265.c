// SPDX-License-Identifier: LGPL-3.0-or-later
// Settings follow libheif v1.23.7's encoder_x265.cc (Copyright 2017 Dirk
// Farin) and the pinned benchmark. No libheif linkage or frame copies here.
#define _POSIX_C_SOURCE 200809L
#include <stdint.h>
#include <stdio.h>
#include <x265.h>
#include "timing.h"

// x265 resolves depth libraries and initializes shared primitives during
// setup. Serialize those calls across bridge clients, including tile workers.
// Picture processing and callbacks remain independent for each encoder.
#ifdef _WIN32
#include <windows.h>
static SRWLOCK setup = SRWLOCK_INIT;
static void lock_setup(void) { AcquireSRWLockExclusive(&setup); }
static void unlock_setup(void) { ReleaseSRWLockExclusive(&setup); }
#else
#include <pthread.h>
static pthread_mutex_t setup = PTHREAD_MUTEX_INITIALIZER;
static void lock_setup(void) { pthread_mutex_lock(&setup); }
static void unlock_setup(void) { pthread_mutex_unlock(&setup); }
#endif

typedef struct {
    const uint8_t *data;
    size_t size;
} Nal;

typedef void (*Packet)(void *, const Nal *, size_t, int release_input);

typedef struct {
    uint32_t width, height, quality, threads;
    uint32_t depth, chroma, lossless, identity, alpha, hdr_transfer, chroma_location;
} Options;

// A depth of zero asks for the linked library's native bit depth. In the
// Linux SDK the encoder may be absent on a decode-only installation.
int heif_rs_x265_available(void) {
    lock_setup();
    const x265_api *api = x265_api_get(0);
    unlock_setup();
    return api != NULL;
}

const char *heif_rs_x265_version(void) {
    lock_setup();
    const x265_api *api = x265_api_get(8);
    unlock_setup();
    return api && api->version_str ? api->version_str : "unknown";
}

// Resolve once per operation, before Rust expands a caller-owned frame.
// The library owns the returned dispatch table for the selected depth.
const x265_api *heif_rs_x265_api(unsigned depth, Timing *timing) {
    (void)timing;
    if (depth != 8 && depth != 10 && depth != 12) return NULL;
    const x265_api *api;
    lock_setup();
    NATIVE(api = x265_api_get((int)depth));
    unlock_setup();
    if (!api || api->bit_depth != (int)depth || api->sizeof_param != sizeof(x265_param) ||
        api->sizeof_picture != sizeof(x265_picture)) return NULL;
    return api;
}

// The encoder owns these payloads only until its next encode or close.
// Convert Annex B to borrowed NALs, then finish the Rust mux synchronously.
static int emit(const x265_nal *nals, uint32_t count, Packet packet, void *output,
                int release_input) {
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
    packet(output, units, used, release_input);
    return 0;
}

// Build 212 alone takes an array of output layer pointers. It indexes the
// array even when a caller has no use for the reconstructed picture.
static int encode_picture(const x265_api *api, x265_encoder *encoder, x265_nal **nals,
                          uint32_t *count, x265_picture *in, x265_picture *out) {
#if X265_BUILD == 212
    x265_picture *layers[MAX_LAYERS] = {out};
    return api->encoder_encode(encoder, nals, count, in, layers);
#else
    return api->encoder_encode(encoder, nals, count, in, out);
#endif
}

// Matches encoder::StillControls. Only bounded settings are forwarded to x265.
typedef struct {
    uint32_t primaries, transfer, matrix, full_range;
    uint32_t preset, tune, tu_depth, complexity;
    int32_t log_level;
    uint32_t frame_threads;
    int32_t pools, rd;
    double crf;
    uint32_t aspect_h, aspect_v, omit_color_description;
} StillControls;

int heif_rs_x265(const x265_api *api, const uint8_t *y, size_t y_size,
                 const uint8_t *uv, size_t uv_size,
                 const Options *options, const StillControls *s, Packet packet, void *output, Timing *timing) {
    (void)timing;
    if (!options) return -1;
    static const char *const presets[] = {"ultrafast","superfast","veryfast","faster","fast",
                                          "medium","slow","slower","veryslow","placebo"};
    static const char *const tunes[] = {"psnr","ssim","grain","fastdecode"};
    if (s && (s->preset >= 10 || s->tune >= 4 || s->frame_threads > 64 || s->pools > 64 ||
              s->tu_depth > 4 || s->complexity > 100 || s->rd > 6 || s->crf > 51 ||
              s->primaries > 255 || s->transfer > 255 || s->matrix > 255)) return -1;
    unsigned w = options->width, h = options->height;
    unsigned quality = options->quality, threads = options->threads;
    unsigned depth = options->depth;
    unsigned hdr = options->hdr_transfer;
    const char *locations[] = {NULL, "0", "1", "2", "3", "4", "5"};
    if (options->chroma_location > 6 || (options->chroma_location && options->chroma != 1)) return -1;
    if (!y || !packet || !w || !h || w > 65535 || h > 65535 ||
        quality > 100 || (!threads && !options->alpha) || threads > 64 || options->lossless > 1 ||
        !api || api->bit_depth != (int)depth || (depth > 8 && ((uintptr_t)y & 1)) ||
        (options->alpha && options->chroma) ||
        (hdr && ((hdr != 16 && hdr != 18) || options->chroma != 1 || depth != 10)) ||
        options->identity > 1 || (options->identity &&
        (options->chroma != 3 || (depth != 8 && depth != 10) || !options->lossless))) return -1;
    // libheif rounds both axes even before x265, even for monochrome and
    // 4:4:4. Rust replicates the last visible row and column in each plane.
    unsigned width = w < 64 ? 64 : (w + 1u) & ~1u;
    unsigned height = h < 64 ? 64 : (h + 1u) & ~1u;
    if ((uint64_t)width * height > 142606336) return -1;
    size_t stride = (size_t)width * (depth > 8 ? 2 : 1);
    size_t luma = stride * height;
    const int spaces[] = {X265_CSP_I400, X265_CSP_I420, X265_CSP_I422, X265_CSP_I444};
    if (options->chroma >= sizeof(spaces) / sizeof(spaces[0])) return -1;
    int csp = spaces[options->chroma];
    size_t uv_stride = csp == X265_CSP_I444 ? stride : stride / 2;
    size_t chroma = csp == X265_CSP_I400 ? 0 :
                    uv_stride * (csp == X265_CSP_I420 ? height / 2 : height);
    if (y_size != luma || uv_size != 2 * chroma ||
        (chroma && (!uv || (depth > 8 && ((uintptr_t)uv & 1))))) return -1;

    // libheif chooses CTU from the visible dimensions, before padding.
    // x265 2.5 release notes, Encoder enhancements #4, document per-instance
    // CU sizes despite the older warning still present in x265.h. Use this
    // from the tested 3.5 ABI onwards. Never call process-wide x265_cleanup.
    const char *ctu = "64";
#if X265_BUILD >= 199
    unsigned shorter = w < h ? w : h;
    if (shorter < 64) ctu = shorter < 32 ? "16" : "32";
#endif

    x265_param *p;
    NATIVE(p = api->param_alloc());
    if (!p) return -1;
    x265_encoder *encoder = NULL;
    x265_picture *pic = NULL;
    int status = -1, error;
    lock_setup();
    NATIVE(error = api->param_default_preset(p, s ? presets[s->preset] : "medium", s ? tunes[s->tune] : "ssim"));
    if (error) goto setup_finished;
    // Match the plugin's order: apply the profile before setting chroma.
    const char *profile = depth == 12 ? "main12-intra" :
                          depth == 10 ? "main10-intra" : "mainstillpicture";
    NATIVE(error = api->param_apply_profile(p, profile));
    if (error) goto setup_finished;
    p->totalFrames = 1;
    p->internalCsp = csp;
    p->internalBitDepth = (int)depth;
    p->sourceWidth = (int)width;
    p->sourceHeight = (int)height;
    p->fpsNum = 1;
    p->fpsDenom = 25;
    p->logLevel = s ? s->log_level : X265_LOG_NONE;
    p->rc.rfConstant = (100 - quality) / 2.0;
    p->bLossless = (int)options->lossless;
    char pools[12] = "none", frames[12] = "1", tu[12] = "2", cp[12], tc[12], mc[12], sar[24] = "";
    if (s) {
        if (!options->alpha && s->aspect_h != s->aspect_v && s->aspect_h && s->aspect_v &&
            s->aspect_h <= UINT16_MAX && s->aspect_v <= UINT16_MAX)
            snprintf(sar, sizeof(sar), "%u:%u", s->aspect_h, s->aspect_v);
        if (s->pools > 0) snprintf(pools, sizeof(pools), "%d", s->pools);
        snprintf(frames, sizeof(frames), "%u", s->frame_threads);
        snprintf(tu, sizeof(tu), "%u", s->tu_depth);
        snprintf(cp, sizeof(cp), "%u", s->primaries);
        snprintf(tc, sizeof(tc), "%u", s->transfer);
        snprintf(mc, sizeof(mc), "%u", s->matrix);
        if (s->crf >= 0) p->rc.rfConstant = s->crf;
    } else if (threads > 1) snprintf(pools, sizeof(pools), "%u", threads - 1);
    const int skip_color = options->alpha || (s && s->omit_color_description);
    const char *settings[][2] = {
        {"info", "0"}, {"limit-modes", "0"}, {"limit-refs", "0"}, {"ctu", ctu},
        {"rskip", "0"}, {"rect", "1"}, {"amp", "1"}, {"aq-mode", "1"},
        {"psy-rd", "1.0"}, {"psy-rdoq", "1.0"}, {"range", (s ? !s->full_range : hdr != 0) ? "limited" : "full"},
        {"sar", sar[0] ? sar : NULL},
        {"colorprim", skip_color ? NULL : s ? cp : hdr ? "9" : "1"},
        {"transfer", skip_color ? NULL : s ? tc : hdr == 16 ? "16" : hdr == 18 ? "18" : "13"},
        {"colormatrix", skip_color ? NULL : s ? mc : hdr ? "9" : options->identity ? "0" : "6"},
        {"chromaloc", hdr ? "1" : locations[options->chroma_location]}, // centred 2x2 box filter
        {"tu-intra-depth", tu},
        {"rd-refine", s && s->complexity >= 60 ? "1" : NULL},
        {"rd", s && s->complexity >= 60 ? "6" : NULL},
        {"cu-lossless", s && s->complexity >= 70 ? "1" : NULL},
        {"wpp", s && s->complexity >= 90 ? "0" : NULL},
        // libheif creates a new alpha encoder. Its copy_parameters_from
        // does not copy private x265:* settings. Preserve the native defaults
        // unless an explicit per-pass budget was requested.
        {"frame-threads", (s ? s->frame_threads : threads) ? frames : NULL},
        {"pools", (s ? s->pools >= 0 : threads != 0) ? pools : NULL},
    };
    for (size_t i = 0; i < sizeof(settings) / sizeof(settings[0]); ++i) {
        if (!settings[i][1]) continue;
        NATIVE(error = api->param_parse(p, settings[i][0], settings[i][1]));
        if (error) goto setup_finished;
    }
    if (s && s->rd >= 0) p->rdLevel = s->rd;
    // x265 API docs ("Encoder" and "--copy-pic"): in copy mode encode
    // copies all input planes on submission. Keep the original lifetime
    // for older ABIs and the original RGB and 8/10-bit 4:2:0 paths.
    int release_input = 0;
#if X265_BUILD >= 199
    p->bCopyPicToFrame = 1;
    release_input = (options->chroma != 1 || depth == 12) && !options->identity;
#endif
    NATIVE(encoder = api->encoder_open(p));
setup_finished:
    unlock_setup();
    if (!encoder) goto done;
    NATIVE(pic = api->picture_alloc());
    if (!pic) goto done;
    NATIVE(api->picture_init(p, pic));
    pic->bitDepth = (int)depth;
    // x265's input fields are void*, but the encoder only reads these samples.
    pic->planes[0] = (void *)y;
    pic->stride[0] = (int)stride;
    if (chroma) {
        pic->planes[1] = (void *)uv;
        pic->planes[2] = (void *)(uv + chroma);
        pic->stride[1] = pic->stride[2] = (int)uv_stride;
    }

    // One picture in, at most one delayed picture on flush. No callback
    // runs inside a native timing interval.
    int produced = 0;
    for (int flush = 0; flush <= 1; ++flush) {
        x265_nal *nals = NULL;
        uint32_t count = 0;
        int frames;
        NATIVE(frames = encode_picture(api, encoder, &nals, &count, flush ? NULL : pic, NULL));
        if (!frames && !count) continue;
        if (frames != 1 || produced) goto done;
        if (release_input) {
            // We now have the sole picture's NALs. Drop the last descriptor
            // pointing to Rust storage before permitting the callback to
            // free it. Any remaining flush uses NULL as its input.
            NATIVE(api->picture_free(pic));
            pic = NULL;
        }
        if (emit(nals, count, packet, output, release_input)) goto done;
        produced = 1;
    }
    if (produced) status = 0;
done:
    if (pic) NATIVE(api->picture_free(pic));
    if (encoder) NATIVE(api->encoder_close(encoder));
    NATIVE(api->param_free(p));
    return status;
}

#include "sequence.h"

typedef struct {
    const x265_api *api;
    x265_param *params;
    x265_encoder *encoder;
    uint32_t keyint, b_frames, open_gop;
} HevcSequence;

void heif_rs_x265_sequence_close(HevcSequence *seq) {
    if (seq->encoder) seq->api->encoder_close(seq->encoder);
    if (seq->params) seq->api->param_free(seq->params);
    free(seq);
}

// x265_encoder_headers and x265_encoder_encode both guarantee sequential
// storage. bAnnexB=0 makes every NAL start with a four-byte length.
static int sequence_packet(const x265_nal *nals, uint32_t n, SequencePacket *out) {
    if (!nals || !n) return -1;
    out->data = nals[0].payload;
    out->size = 0;
    out->sync = 0;
    for (uint32_t i = 0; i < n; ++i) {
        if (nals[i].sizeBytes < 7 || nals[i].sizeBytes > (256u << 20) - out->size) return -1;
        out->size += nals[i].sizeBytes;
        if (nals[i].type == NAL_UNIT_CODED_SLICE_IDR_W_RADL ||
            nals[i].type == NAL_UNIT_CODED_SLICE_IDR_N_LP ||
            nals[i].type == NAL_UNIT_CODED_SLICE_CRA) out->sync = 1;
    }
    return 1;
}

HevcSequence *heif_rs_x265_sequence_new(const SequenceConfig *s, SequencePacket *headers) {
    if (!valid_sequence(s) || s->b_frames > 16 || (s->b_pyramid && s->b_frames < 2) ||
        (s->open_gop && s->keyint == 1) ||
        (s->b_frames && s->keyint && s->b_frames + 2 > s->keyint)) return NULL;
    const x265_api *api = heif_rs_x265_api(s->depth, NULL);
    if (!api) return NULL;
    HevcSequence *seq = calloc(1, sizeof(*seq));
    if (!seq) return NULL;
    seq->api = api;
    seq->keyint = s->keyint;
    seq->b_frames = s->b_frames;
    seq->open_gop = s->open_gop;
    x265_param *p = seq->params = api->param_alloc();
    lock_setup();
    if (!p || api->param_default_preset(p, s->content ? "slow" : "medium", s->content ? "ssim" : NULL)) goto done;
    if (s->content) {
        // Use the public libheif 1.23.7 defaults only for a sequence profile.
        // Native callers without one keep the existing x265 encoder choices.
        const char *settings[][2] = {
            {"limit-modes", "0"}, {"limit-refs", "0"}, {"rskip", "0"},
            {"rect", "1"}, {"amp", "1"}, {"aq-mode", "1"}, {"psy-rd", "1.0"},
            {"psy-rdoq", "1.0"}, {"tu-intra-depth", "2"},
        };
        for (size_t i = 0; i < sizeof(settings) / sizeof(settings[0]); ++i)
            if (api->param_parse(p, settings[i][0], settings[i][1])) goto done;
    }
    p->sourceWidth = (int)s->width;
    p->sourceHeight = (int)s->height;
    p->internalBitDepth = (int)s->depth;
    const int spaces[] = {X265_CSP_I400, X265_CSP_I420, X265_CSP_I422, X265_CSP_I444};
    p->internalCsp = spaces[s->chroma];
    // x265 4.1 writes an extra HRD flag into the SPS if VUI timing is
    // disabled. Keep it enabled. The first frame gives a nominal rate for
    // rate control, while stts carries the exact duration of every frame.
    // Keep extreme media clocks out of x265's signed FPS calculations.
    const int nominal = s->timescale <= INT32_MAX && s->first_duration <= INT32_MAX &&
                        s->timescale >= s->first_duration &&
                        s->timescale <= (uint64_t)s->first_duration * 1000;
    p->fpsNum = nominal ? s->timescale : 25;
    p->fpsDenom = nominal ? s->first_duration : 1;
    p->bEmitVUITimingInfo = 1;
    p->bEmitInfoSEI = 0;
    p->logLevel = X265_LOG_NONE;
    p->bAnnexB = 0;
    p->bRepeatHeaders = 0;
    p->bOpenGOP = (int)s->open_gop;
    p->bframes = (int)s->b_frames;
    p->bFrameAdaptive = 0;
    // Keep flat B pictures as the default for readers with limited draining.
    p->bBPyramid = (int)s->b_pyramid;
    p->lookaheadDepth = s->keyint == 1 ? 0 : p->bframes + 3;
    p->scenecutThreshold = 0;
    // keyint=1 makes x265 switch to its intra-only profile and repeat
    // parameter sets in samples. For hvc1, force every input to IDR below
    // and keep all parameter sets exclusively in the sample description.
    if (s->keyint) p->keyframeMax = s->keyint == 1 ? 2 : (int)s->keyint;
    if (!s->content) p->keyframeMin = 1;
    else if (s->keyint_min) p->keyframeMin = (int)s->keyint_min;
    p->frameNumThreads = 1;
    p->rc.rfConstant = (100 - s->quality) / 2.0;
    p->bLossless = (int)s->lossless;
    p->vui.bEnableVideoSignalTypePresentFlag = 1;
    p->vui.bEnableVideoFullRangeFlag = (int)s->full_range;
    p->vui.bEnableColorDescriptionPresentFlag = 1;
    p->vui.colorPrimaries = (int)s->primaries;
    p->vui.transferCharacteristics = (int)s->transfer;
    p->vui.matrixCoeffs = (int)s->matrix;
#if X265_BUILD >= 199
    p->bCopyPicToFrame = 1;
    uint32_t side = s->width < s->height ? s->width : s->height;
    p->maxCUSize = side < 32 ? 16 : side < 64 ? 32 : 64;
#endif
    // x265 4.1 can change edge samples in lossless P and B pictures
    // exactly one CTU wide, including high-depth Alpha after an IDR.
    // Use two columns or, at the minimum CTU size, disable full-pel search.
    if (s->keyint != 1 && s->lossless && s->width == p->maxCUSize) {
        if (p->maxCUSize > 16) p->maxCUSize /= 2;
        else p->searchRange = 0;
    }
    char pools[8] = "none";
    if (s->threads > 1) snprintf(pools, sizeof(pools), "%u", s->threads - 1);
    if (api->param_parse(p, "pools", pools)) goto done;
    seq->encoder = api->encoder_open(p);
done:
    unlock_setup();
    x265_nal *nals = NULL;
    uint32_t count = 0;
    if (!seq->encoder || api->encoder_headers(seq->encoder, &nals, &count) < 0 ||
        sequence_packet(nals, count, headers) < 0) {
        heif_rs_x265_sequence_close(seq);
        return NULL;
    }
    return seq;
}

int heif_rs_x265_sequence_push(HevcSequence *seq, const uint8_t *data, size_t size,
                               int64_t index, SequencePacket *out) {
    const x265_api *api = seq->api;
    x265_param *p = seq->params;
    x265_picture in, result;
    if (data) {
        size_t bytes = p->internalBitDepth > 8 ? 2 : 1;
        size_t stride = (size_t)p->sourceWidth * bytes;
        size_t y = stride * p->sourceHeight;
        size_t uv_stride = p->internalCsp == X265_CSP_I444 ? stride : stride/2;
        size_t uv = p->internalCsp == X265_CSP_I400 ? 0 :
            uv_stride * (p->internalCsp == X265_CSP_I420 ? p->sourceHeight/2 : p->sourceHeight);
        if (size != y + 2*uv || (bytes == 2 && ((uintptr_t)data & 1))) return -1;
        api->picture_init(p, &in);
        in.pts = index;
        // Let x265 close a short final mini-GOP with a reference picture.
        // Hard-coded B requests cannot predict the last input at push time.
        if (!index || (seq->keyint && index % seq->keyint == 0))
            in.sliceType = index && seq->open_gop ? X265_TYPE_I : X265_TYPE_IDR;
        else
            in.sliceType = (seq->b_frames || !seq->keyint) ? X265_TYPE_AUTO : X265_TYPE_P;
        in.bitDepth = p->internalBitDepth;
        in.planes[0] = (void *)data;
        in.stride[0] = (int)stride;
        if (uv) {
            in.planes[1] = (void *)(data + y);
            in.planes[2] = (void *)(data + y + uv);
            in.stride[1] = in.stride[2] = (int)uv_stride;
        }
    }
    x265_nal *nals = NULL;
    uint32_t count = 0;
    int frames = encode_picture(api, seq->encoder, &nals, &count, data ? &in : NULL, &result);
    if (frames <= 0) return frames;
    out->index = result.pts;
    return sequence_packet(nals, count, out);
}
