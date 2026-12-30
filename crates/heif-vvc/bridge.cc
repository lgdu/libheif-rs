// SPDX-License-Identifier: LGPL-3.0-or-later
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <new>

#ifdef HEIF_VVDEC
#include <vvdec/vvdec.h>
#endif
#ifdef HEIF_FFMPEG
extern "C" {
#include <libavcodec/avcodec.h>
}
#endif
namespace {
// The native planes live until the next call on the same decoder.
struct Frame {
  const uint8_t* plane[3];
  int stride[3];
  int w, h, depth, chroma;
  int64_t id;
  int primaries, transfer, matrix, full;
};

struct Decoder {
#ifdef HEIF_VVDEC
  vvdecDecoder* vv = nullptr;
  vvdecFrame* output = nullptr;
  int decode(const uint8_t* data, int len, int64_t id, Frame& frame) {
    if (output) {
      int err = vvdec_frame_unref(vv, output);
      output = nullptr;
      if (err != VVDEC_OK) return -1;
    }
    if (!data && draining) return 0;
    vvdecAccessUnit au{};
    // The decoder reads this Annex B access unit synchronously. Compressed
    // bytes are copied to its own bitstream storage for parallel processing.
    au.payload = const_cast<unsigned char*>(data);
    au.payloadSize = au.payloadUsedSize = len;
    au.cts = id;
    au.ctsValid = true;
    int ret = data ? vvdec_decode(vv, &au, &output) : vvdec_flush(vv, &output);
    if (ret == VVDEC_EOF && !data && !output) {
      draining = true;
      return 0;
    }
    if (ret != VVDEC_OK && ret != VVDEC_TRY_AGAIN) return -1;
    if (!output) return 0;
    const auto& f = *output;
    if (!f.ctsValid || f.frameFormat != VVDEC_FF_PROGRESSIVE ||
        f.colorFormat < VVDEC_CF_YUV400_PLANAR || f.colorFormat > VVDEC_CF_YUV444_PLANAR ||
        f.numPlanes != (f.colorFormat == VVDEC_CF_YUV400_PLANAR ? 1u : 3u)) return -1;
    frame.w = f.width;
    frame.h = f.height;
    frame.depth = f.bitDepth;
    frame.chroma = f.colorFormat;
    frame.id = f.cts;
    // In H.266 the range flag is part of the VUI colour description.
    // A VUI with only e.g. aspect ratio carries no colour information.
    const auto* vui = f.picAttributes ? f.picAttributes->vui : nullptr;
    if (vui && vui->colourDescriptionPresentFlag) {
      frame.primaries = vui->colourPrimaries;
      frame.transfer = vui->transferCharacteristics;
      frame.matrix = vui->matrixCoefficients;
      frame.full = vui->videoFullRangeFlag;
    }
    for (unsigned i = 0; i < f.numPlanes; ++i) {
      auto& plane = f.planes[i];
      unsigned w = i && frame.chroma != 3 ? (f.width + 1)/2 : f.width;
      unsigned h = i && frame.chroma == 1 ? (f.height + 1)/2 : f.height;
      if (plane.width != w || plane.height != h ||
          plane.bytesPerSample != (f.bitDepth + 7)/8) return -1;
      frame.plane[i] = plane.ptr;
      frame.stride[i] = plane.stride;
    }
    return 1;
  }
#endif
#ifdef HEIF_FFMPEG
  AVCodecContext* ctx = nullptr;
  AVPacket* pkt = nullptr;
  AVCodecParserContext* parser = nullptr;
  AVFrame* pic = nullptr;
  int ffmpeg(const uint8_t* data, int len, int64_t id, Frame& frame) {
    // av_new_packet provides FFmpeg's required zero padding.
    if (data) {
      if (av_new_packet(pkt, len) < 0) return -1;
      std::memcpy(pkt->data, data, len);
      pkt->pts = id;
      // FFmpeg 7.1's VVC decoder needs the complete-frame parser to
      // populate the codec's CICP fields. Keep the original packet and
      // tag intact, using the parser only for signalling, as in libheif.
      if (parser) {
        uint8_t* parsed = nullptr;
        int size = 0;
        av_parser_parse2(parser, ctx, &parsed, &size, pkt->data, pkt->size,
                         AV_NOPTS_VALUE, AV_NOPTS_VALUE, 0);
      }
      int ret = avcodec_send_packet(ctx, pkt);
      av_packet_unref(pkt);
      if (ret < 0) return -1;
    } else if (!draining) {
      if (avcodec_send_packet(ctx, nullptr) < 0) return -1;
      draining = true;
    }
    int ret = avcodec_receive_frame(ctx, pic);
    if (ret == AVERROR_EOF || ret == AVERROR(EAGAIN)) return 0;
    if (ret < 0 || pic->decode_error_flags || pic->pts == AV_NOPTS_VALUE ||
        (pic->flags & AV_FRAME_FLAG_CORRUPT)) return -1;
    int chroma = 0, depth = 8;
    switch (pic->format) {
      case AV_PIX_FMT_GRAY8: break;
      case AV_PIX_FMT_GRAY10: depth = 10; break;
      case AV_PIX_FMT_YUV420P: case AV_PIX_FMT_YUVJ420P: chroma = 1; break;
      case AV_PIX_FMT_YUV422P: case AV_PIX_FMT_YUVJ422P: chroma = 2; break;
      case AV_PIX_FMT_YUV444P: case AV_PIX_FMT_YUVJ444P: chroma = 3; break;
      case AV_PIX_FMT_YUV420P10: chroma = 1; depth = 10; break;
      case AV_PIX_FMT_YUV422P10: chroma = 2; depth = 10; break;
      case AV_PIX_FMT_YUV444P10: chroma = 3; depth = 10; break;
      default: return -1;
    }
    // Prefer the picture's own values on delayed output. Some versions of
    // libavcodec only set the context. As in the libheif FFmpeg plugin,
    // unspecified range (anything but JPEG/full) is limited.
    const int primaries = pic->color_primaries != AVCOL_PRI_UNSPECIFIED
                              ? pic->color_primaries : ctx->color_primaries;
    const int transfer = pic->color_trc != AVCOL_TRC_UNSPECIFIED
                             ? pic->color_trc : ctx->color_trc;
    const int matrix = pic->colorspace != AVCOL_SPC_UNSPECIFIED
                           ? pic->colorspace : ctx->colorspace;
    const int range = pic->color_range != AVCOL_RANGE_UNSPECIFIED
                          ? pic->color_range : ctx->color_range;
    frame = {{pic->data[0], pic->data[1], pic->data[2]},
             {pic->linesize[0], pic->linesize[1], pic->linesize[2]},
             pic->width, pic->height, depth, chroma, pic->pts,
             primaries, transfer, matrix, range == AVCOL_RANGE_JPEG};
    return 1;
  }
#endif
  bool draining = false;
  ~Decoder() {
#ifdef HEIF_FFMPEG
    av_frame_free(&pic);
    av_packet_free(&pkt);
    if (parser) av_parser_close(parser);
    avcodec_free_context(&ctx);
#endif
#ifdef HEIF_VVDEC
    if (output) vvdec_frame_unref(vv, output);
    if (vv) vvdec_decoder_close(vv);
#endif
  }
  bool open(int ff, int threads) {
#ifdef HEIF_FFMPEG
    if (ff) {
      const auto* codec = avcodec_find_decoder_by_name("vvc");
      if (!codec) return false;
      ctx = avcodec_alloc_context3(codec);
      pkt = av_packet_alloc();
      pic = av_frame_alloc();
      if (!ctx || !pkt || !pic) return false;
      parser = av_parser_init(codec->id);
      if (parser) parser->flags |= PARSER_FLAG_COMPLETE_FRAMES;
      ctx->max_pixels = 64 << 20;
      ctx->thread_count = threads;
      ctx->thread_type = FF_THREAD_SLICE;
      ctx->err_recognition = AV_EF_EXPLODE;
      return avcodec_open2(ctx, codec, nullptr) == 0;
    }
#endif
#ifdef HEIF_VVDEC
    if (!ff) {
      vvdecParams params;
      vvdec_params_default(&params);
#if defined(__aarch64__) || defined(_M_ARM64)
      // These ARM64 builds disagree with scalar and FFmpeg even when
      // called directly. See tools/compatibility/vvc_dispatch.py.
      const char* version = vvdec_get_version();
      if (std::strcmp(version, "3.3.0") == 0 ||
          std::strcmp(version, "3.4.0-dev") == 0) {
        params.simd = VVDEC_SIMD_SCALAR;
      }
#endif
      params.threads = threads;
      // The default parse delay grows with the worker count. Bound it
      // independently to keep 32-thread playback within the packet budget.
      params.parseDelay = 8;
      params.logLevel = VVDEC_SILENT;
      vv = vvdec_decoder_open(&params);
      return vv != nullptr;
    }
#endif
    (void)ff;
    (void)threads;
    return false;
  }
};
}  // namespace

extern "C" const char* heif_rs_vvc_version(int ff) {
#ifdef HEIF_FFMPEG
  // VVC was experimental before FFmpeg 7.1. A library may also have
  // been configured without the native decoder.
  if (ff && avcodec_version() >= AV_VERSION_INT(61, 19, 100)) {
    const auto* codec = avcodec_find_decoder_by_name("vvc");
    if (codec && !(codec->capabilities & AV_CODEC_CAP_EXPERIMENTAL))
      return AV_STRINGIFY(LIBAVCODEC_VERSION);
  }
#endif
#ifdef HEIF_VVDEC
  if (!ff) return vvdec_get_version();
#endif
  (void)ff;
  return nullptr;
}

extern "C" Decoder* heif_rs_vvc_decoder(int ff, int threads) {
  auto* d = new (std::nothrow) Decoder;
  if (d && d->open(ff, threads)) return d;
  delete d;
  return nullptr;
}

extern "C" void heif_rs_vvc_close(Decoder* d) { delete d; }

extern "C" int heif_rs_vvc_decode(Decoder* d, const uint8_t* data, int len,
                                    int64_t id, Frame* frame) {
#ifdef HEIF_VVDEC
  if (d->vv) return d->decode(data, len, id, *frame);
#endif
#ifdef HEIF_FFMPEG
  return d->ffmpeg(data, len, id, *frame);
#else
  (void)d; (void)data; (void)len; (void)id; (void)frame;
  return -1;
#endif
}

#ifdef HEIF_VVENC
#include <vvenc/vvenc.h>
#endif
#ifdef HEIF_UVG
#include <uvg266.h>
#endif

namespace {
struct Config {
  int uvg, width, height, depth, chroma, full, primaries, transfer, matrix;
  int quality, lossless, gop, keyint, duration, timescale;
};

struct Encoder {
  Config cfg;
  uint8_t* output = nullptr;
  int capacity = 0;
#ifdef HEIF_VVENC
  vvencEncoder* vv = nullptr;
  vvencYUVBuffer picture{};
  bool finished = false;

  bool vvopen() {
    vvenc_config params{};
    const int fps = (cfg.timescale + cfg.duration / 2) / cfg.duration;
    if (vvenc_init_default(&params, cfg.width, cfg.height, fps, 0,
                           63 - cfg.quality * 63 / 100, VVENC_MEDIUM)) return false;
    for (int i = 0; i < 2; ++i) {
      params.m_inputBitDepth[i] = params.m_outputBitDepth[i] =
          params.m_internalBitDepth[i] = cfg.depth;
    }
    params.m_internChromaFormat = cfg.chroma ? VVENC_CHROMA_420 : VVENC_CHROMA_400;
    params.m_FrameRate = cfg.timescale;
    params.m_FrameScale = cfg.duration;
    // cts is a frame tag. The container writer retains exact variable durations.
    // One tick per frame avoids the native 27 MHz divisibility restriction.
    params.m_TicksPerSecond = -1;
    params.m_verbosity = VVENC_SILENT;
    if (cfg.keyint) params.m_IntraPeriod = cfg.keyint;
    if (cfg.gop == 1) params.m_IntraPeriod = 1;
    if (cfg.gop == 2) {
      params.m_picReordering = 0;
      params.m_GOPSize = 8;
      params.m_DecodingRefreshType = VVENC_DRT_NONE;
      params.m_poc0idr = true;
    }
    vv = vvenc_encoder_create();
    if (!vv || vvenc_encoder_open(vv, &params) != VVENC_OK) return false;
    vvenc_YUVBuffer_default(&picture);
    vvenc_YUVBuffer_alloc_buffer(&picture, params.m_internChromaFormat,
                                 cfg.width, cfg.height);
    for (int i = 0; i < (cfg.chroma ? 3 : 1); ++i) {
      if (!picture.planes[i].ptr) return false;
    }
    capacity = cfg.width * cfg.height * 4 + 65536;
    output = new (std::nothrow) uint8_t[capacity];
    return output;
  }

  int vvstep(const uint8_t* src, int64_t index, int64_t& pts) {
    if (finished) return -1;
    if (src) {
      for (int i = 0; i < (cfg.chroma ? 3 : 1); ++i) {
        auto& plane = picture.planes[i];
        for (int y = 0; y < (cfg.height >> (i != 0)); ++y) {
          auto* row = plane.ptr + y * plane.stride;
          for (int x = 0; x < (cfg.width >> (i != 0)); ++x) {
            row[x] = *src++;
            if (cfg.depth == 10) row[x] |= *src++ << 8;
          }
        }
      }
      picture.cts = index;
      picture.ctsValid = true;
    }
    vvencAccessUnit au{};
    au.payload = output;
    au.payloadSize = capacity;
    if (vvenc_encode(vv, src ? &picture : nullptr, &au, &finished)) return -1;
    // A stage-parallel encoder can have queued pictures but no AU ready
    // on this flush call. Only encodeDone marks the end of the stream.
    if (!src && !finished && !au.payloadUsedSize) return -2;  // DRAIN_PENDING
    if (au.payloadUsedSize && !au.ctsValid) return -1;
    pts = au.cts;
    return au.payloadUsedSize;
  }
#endif
#ifdef HEIF_UVG
  const uvg_api* api = nullptr;
  uvg_config* params = nullptr;
  uvg_encoder* uvg = nullptr;

  bool uvgopen() {
    if (UVG_BIT_DEPTH != 8 || !(api = uvg_api_get(8))) return false;
    if (!(params = api->config_alloc()) || !api->config_init(params)) return false;
    params->width = cfg.width;
    params->height = cfg.height;
    params->input_format = cfg.chroma ? UVG_FORMAT_P420 : UVG_FORMAT_P400;
    params->vui.fullrange = cfg.full;
    params->vui.colorprim = cfg.primaries;
    params->vui.transfer = cfg.transfer;
    params->vui.colormatrix = cfg.matrix;
    params->qp = ((100 - cfg.quality) * 51 + 50) / 100;
    // Only the explicit libheif-compatible entry points can enable this.
    // VVenC's plugin ignores the flag and keeps its normal QP mapping.
    params->lossless = cfg.lossless;
    if (cfg.keyint) params->intra_period = cfg.keyint;
    if (cfg.gop == 1) params->intra_period = 1;
    if (cfg.gop == 2) params->gop_lowdelay = 1;
    // uvg266 expects frames/second. libheif 1.23.7 passes seconds/frame.
    params->framerate_num = cfg.timescale;
    params->framerate_denom = cfg.duration;
    params->threads = 0;
    uvg = api->encoder_open(params);
    return uvg;
  }

  int uvgstep(const uint8_t* src, int64_t index, int64_t& pts) {
    uvg_picture* input = nullptr;
    if (src) {
      input = api->picture_alloc_csp(cfg.chroma ? UVG_CSP_420 : UVG_CSP_400,
                                     cfg.width, cfg.height);
      if (!input) return -1;
      input->pts = index;
      for (int i = 0; i < (cfg.chroma ? 3 : 1); ++i) {
        int w = cfg.width >> (i != 0);
        int stride = input->stride >> (i != 0);
        for (int y = 0; y < (cfg.height >> (i != 0)); ++y) {
          std::memcpy(input->data[i] + y * stride, src, w);
          src += w;
        }
      }
    }
    uvg_picture* original = nullptr;
    uvg_data_chunk* chunks = nullptr;
    uint32_t size = 0;
    int ok = api->encoder_encode(uvg, input, &chunks, &size, nullptr, &original, nullptr);
    if (input) api->picture_free(input);
    if (original) {
      pts = original->pts;
      api->picture_free(original);
    } else if (size) ok = 0;
    if (size > (256u << 20)) ok = 0;
    if (ok && size > uint32_t(capacity)) {
      delete[] output;
      output = new (std::nothrow) uint8_t[size];
      if (!output) ok = 0;
      capacity = size;
    }
    uint32_t pos = 0;
    for (auto* p = chunks; ok && p; p = p->next) {
      if (p->len > size - pos || p->len > sizeof(p->data) || !p->len) {
        ok = 0;
        break;
      }
      std::memcpy(output + pos, p->data, p->len);
      pos += p->len;
    }
    if (chunks) api->chunk_free(chunks);
    return ok && size == pos ? int(size) : -1;
  }
#endif

  ~Encoder() {
#ifdef HEIF_VVENC
    if (vv) vvenc_encoder_close(vv);
    vvenc_YUVBuffer_free_buffer(&picture);
#endif
#ifdef HEIF_UVG
    if (uvg) api->encoder_close(uvg);
    if (params) api->config_destroy(params);
#endif
    delete[] output;
  }
};
}  // namespace

extern "C" Encoder* heif_rs_vvc_encoder(const Config* cfg) {
  auto* e = new (std::nothrow) Encoder{*cfg};
  if (!e) return nullptr;
  try {
#ifdef HEIF_UVG
    if (cfg->uvg && e->uvgopen()) return e;
#endif
#ifdef HEIF_VVENC
    if (!cfg->uvg && e->vvopen()) return e;
#endif
  } catch (...) {}
  delete e;
  return nullptr;
}

extern "C" void heif_rs_vvc_free(Encoder* e) { delete e; }

extern "C" int heif_rs_vvc_encode(Encoder* e, const uint8_t* src, int64_t index,
                                    const uint8_t** data, int64_t* pts) {
  int size = -1;
  try {
#ifdef HEIF_UVG
    if (e->uvg) size = e->uvgstep(src, index, *pts);
#endif
#ifdef HEIF_VVENC
    if (e->vv) size = e->vvstep(src, index, *pts);
#endif
  } catch (...) {
    return -1;
  }
  (void)src; (void)index; (void)pts;
  *data = e->output;
  return size <= e->capacity ? size : -1;
}
