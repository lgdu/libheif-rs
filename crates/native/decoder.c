// SPDX-License-Identifier: LGPL-3.0-or-later
// The narrow C boundary owns all codec structs. Rust owns the sample clock,
// packetization, decoder lifetime and the decision to start draining.
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#ifdef HEIF_AV1
#include <dav1d/dav1d.h>
#define NAME(x) heif_rs_av1_alt_##x
#define CODEC_ID AV_CODEC_ID_AV1
#elif defined(HEIF_JPEG)
#define NAME(x) heif_rs_jpeg_alt_##x
#define CODEC_ID AV_CODEC_ID_MJPEG
#else
#define NAME(x) heif_rs_hevc_alt_##x
#define CODEC_ID AV_CODEC_ID_HEVC
#endif
#ifdef HEIF_AOM
#include <aom/aom_decoder.h>
#include <aom/aomdx.h>
#endif
#ifdef HEIF_FFMPEG
#include <libavcodec/avcodec.h>
#include <libavutil/pixdesc.h>
#endif

typedef struct {
    uint8_t *planes[3];
    int stride[3];
    int width, height, depth, chroma, primaries, transfer, matrix, full, key;
    int64_t tag;
#ifdef HEIF_JPEG
    int ink;  // 0 ordinary, 1 converted CMYK (GBR), 2 converted YCCK (YCbCr)
#endif
} Picture;

typedef struct {
#ifdef HEIF_AOM
    aom_codec_ctx_t aom;
    aom_codec_iter_t iter;
    int direct, sent, drained;
#endif
#ifdef HEIF_FFMPEG
    AVCodecContext *ctx;
    AVFrame *frame;
#endif
#ifdef HEIF_AV1
    int header;
    unsigned max_pixels;
#endif
} Decoder;

// Names and versions returned by both libraries have static storage.
const char *NAME(info)(int aom, int version) {
    if (aom) {
#ifdef HEIF_AOM
        return version ? aom_codec_version_str() : "libaom";
#else
        return NULL;
#endif
    }
#ifdef HEIF_FFMPEG
    const AVCodec *codec = avcodec_find_decoder(CODEC_ID);
    if (codec) return version ? av_version_info() : codec->name;
#endif
    return NULL;
}

void NAME(close)(Decoder *d) {
#ifdef HEIF_AOM
    if (d->direct) aom_codec_destroy(&d->aom);
#endif
#ifdef HEIF_FFMPEG
    av_frame_free(&d->frame);
    avcodec_free_context(&d->ctx);
#endif
    free(d);
}

Decoder *NAME(open)(int aom, int threads, unsigned max_pixels) {
    Decoder *d = calloc(1, sizeof(*d));
    if (!d) return NULL;
#ifdef HEIF_AV1
    d->max_pixels = max_pixels;
#endif
    if (aom) {
#ifdef HEIF_AOM
        aom_codec_dec_cfg_t cfg = {0};
        cfg.threads = threads;
        cfg.allow_lowbitdepth = 1;
        if (aom_codec_dec_init(&d->aom, aom_codec_av1_dx(), &cfg, 0) == AOM_CODEC_OK) {
            d->direct = 1;
            return d;
        }
#endif
    } else {
#ifdef HEIF_FFMPEG
        const AVCodec *codec = avcodec_find_decoder(CODEC_ID);
        d->frame = av_frame_alloc();
        d->ctx = avcodec_alloc_context3(codec);
        if (codec && d->frame && d->ctx) {
            d->ctx->thread_count = threads;
            d->ctx->max_pixels = max_pixels;
            d->ctx->err_recognition |= AV_EF_EXPLODE;
            if (avcodec_open2(d->ctx, codec, NULL) >= 0) return d;
        }
#endif
    }
    NAME(close)(d);
    return NULL;
}

#ifdef HEIF_AV1
// Inspect the sequence header before allowing the decoder to allocate
// reference surfaces. This is the same parser used for provisional av1C.
// The optional adapters currently support a single spatial layer.
int NAME(validate)(Decoder *d, const uint8_t *data, size_t len, int profile, int position) {
    Dav1dSequenceHeader seq;
    int ret = dav1d_parse_sequence_header(&seq, data, len);
    if (ret == DAV1D_ERR(ENOENT) && d->header) return 0;
    if (ret || seq.profile != profile ||
        (seq.layout == DAV1D_PIXEL_LAYOUT_I420 && (int)seq.chr != position)) return -1;
    if ((uint64_t)seq.max_width * seq.max_height > d->max_pixels) return -2;
    if (seq.num_operating_points != 1 || (seq.operating_points[0].idc >> 8) > 1) return -3;
    d->header = 1;
    return 0;
}
#endif

// Called only after receive asks for input. A null packet denotes EOF.
// libavcodec may retain a padded packet reference after send returns.
int NAME(send)(Decoder *d, const uint8_t *data, int len, int64_t tag) {
#ifdef HEIF_AOM
    if (d->direct) {
        d->iter = NULL;
        d->sent = 1;
        d->drained = !data;
        return aom_codec_decode(&d->aom, data, len, (void *)(uintptr_t)tag) == AOM_CODEC_OK ? 0 : -1;
    }
#endif
#ifdef HEIF_FFMPEG
    if (!data) return avcodec_send_packet(d->ctx, NULL);
    AVPacket *pkt = av_packet_alloc();
    if (!pkt) return -1;
    int ret = av_new_packet(pkt, len);
    if (!ret) {
        memcpy(pkt->data, data, len);
        pkt->pts = tag;
        ret = avcodec_send_packet(d->ctx, pkt);
    }
    av_packet_free(&pkt);
    return ret;
#else
    return -1;
#endif
}

// 0 = picture, 1 = needs input, 2 = end of stream, negative = error.
// Every plane remains live until the next operation on this decoder.
int NAME(receive)(Decoder *d, Picture *p) {
#ifdef HEIF_AOM
    if (d->direct) {
        if (!d->sent) return 1;
        aom_image_t *img = aom_codec_get_frame(&d->aom, &d->iter);
        if (!img) return d->drained ? 2 : 1;
        if (!!(img->fmt & AOM_IMG_FMT_HIGHBITDEPTH) != (img->bit_depth > 8)) return -1;
        switch (img->fmt & ~AOM_IMG_FMT_HIGHBITDEPTH) {
            case AOM_IMG_FMT_I420: p->chroma = 1; break;
            case AOM_IMG_FMT_I422: p->chroma = 2; break;
            case AOM_IMG_FMT_I444: p->chroma = 3; break;
            default: return -1;
        }
        if (img->monochrome) p->chroma = 0;
        p->width = img->d_w;
        p->height = img->d_h;
        p->depth = img->bit_depth;
        p->primaries = img->cp;
        p->transfer = img->tc;
        p->matrix = img->mc;
        p->full = img->range == AOM_CR_FULL_RANGE;
        p->tag = (int64_t)(uintptr_t)img->user_priv;
        int flags = 0;
        if (aom_codec_control(&d->aom, AOMD_GET_FRAME_FLAGS, &flags)) return -1;
        p->key = !!(flags & AOM_FRAME_IS_KEY);
        for (int i = 0; i < 3; ++i) {
            p->planes[i] = img->planes[i];
            p->stride[i] = img->stride[i];
        }
        return 0;
    }
#endif
#ifdef HEIF_FFMPEG
    AVFrame *img = d->frame;
    int ret = avcodec_receive_frame(d->ctx, img);
    if (ret == AVERROR(EAGAIN)) return 1;
    if (ret == AVERROR_EOF) return 2;
    if (ret < 0 || img->decode_error_flags || (img->flags & AV_FRAME_FLAG_CORRUPT)) return -1;
    // Only native-endian, planar formats with independent color planes.
    switch (img->format) {
        case AV_PIX_FMT_GRAY8: case AV_PIX_FMT_GRAY10: case AV_PIX_FMT_GRAY12:
            p->chroma = 0; break;
        case AV_PIX_FMT_YUV420P: case AV_PIX_FMT_YUVJ420P:
        case AV_PIX_FMT_YUV420P10: case AV_PIX_FMT_YUV420P12:
            p->chroma = 1; break;
        case AV_PIX_FMT_YUV422P: case AV_PIX_FMT_YUVJ422P:
        case AV_PIX_FMT_YUV422P10: case AV_PIX_FMT_YUV422P12:
            p->chroma = 2; break;
        case AV_PIX_FMT_YUV444P: case AV_PIX_FMT_YUVJ444P:
        case AV_PIX_FMT_YUV444P10: case AV_PIX_FMT_YUV444P12:
            p->chroma = 3; break;
#ifdef HEIF_JPEG
        // FFmpeg has already applied K. Only accept an opaque fourth
        // plane and let the caller verify the signalled Adobe transform.
        case AV_PIX_FMT_YUVA444P:
        case AV_PIX_FMT_GBRAP:
            p->ink = img->format == AV_PIX_FMT_GBRAP ? 1 : 2;
            if (p->ink == 2 && img->color_range != AVCOL_RANGE_JPEG) return -1;
            if (!img->data[3] || img->width <= 0 || img->height <= 0 ||
                img->linesize[3] < img->width) return -1;
            for (int y = 0; y < img->height; ++y) {
                const uint8_t *a = img->data[3] + (size_t)y * img->linesize[3];
                for (int x = 0; x < img->width; ++x) if (a[x] != 255) return -1;
            }
            p->chroma = 3; break;
#endif
        case AV_PIX_FMT_GBRP: case AV_PIX_FMT_GBRP10: case AV_PIX_FMT_GBRP12:
            p->chroma = 3; break;
        default: return -1;
    }
    p->width = img->width;
    p->height = img->height;
    p->depth = av_pix_fmt_desc_get(img->format)->comp[0].depth;
    p->primaries = img->color_primaries;
    p->transfer = img->color_trc;
    p->matrix = img->colorspace;
    p->full = img->color_range == AVCOL_RANGE_JPEG;
    p->tag = img->pts;
#ifdef AV_FRAME_FLAG_KEY
    p->key = !!(img->flags & AV_FRAME_FLAG_KEY);
#else
    p->key = img->key_frame;
#endif
    for (int i = 0; i < 3; ++i) {
        p->planes[i] = img->data[i];
        p->stride[i] = img->linesize[i];
    }
    return 0;
#else
    return -1;
#endif
}
