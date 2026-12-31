// SPDX-License-Identifier: LGPL-3.0-or-later
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <new>

#ifdef HEIF_OPENH264
#include <wels/codec_api.h>
#endif
#ifdef HEIF_FFMPEG
extern "C" {
#include <libavcodec/avcodec.h>
}
#endif
#ifdef HEIF_X264
// Keep x264 and Wels NAL enumerators in separate namespaces.
namespace x264_api {
#include <x264.h>
}
#endif

namespace {
// The native planes live until the next call on the same decoder.
struct Frame {
  const uint8_t* plane[3];
  int stride[3];
  int w, h, depth, chroma;
  int64_t id;
  int field_order;  // 0 progressive, 1 top first, 2 bottom first
};

struct Decoder {
#ifdef HEIF_OPENH264
  ISVCDecoder* wels = nullptr;
  int openh264(const uint8_t* packet, int len, int64_t id, Frame& frame) {
    uint8_t* planes[3] = {};
    SBufferInfo info{};
    info.uiInBsTimeStamp = id;
    if (!packet && !draining) {
      int eos = 1;
      if (wels->SetOption(DECODER_OPTION_END_OF_STREAM, &eos)) return -1;
      draining = true;
    }
    auto state = packet ? wels->DecodeFrameNoDelay(packet, len, planes, &info)
                        : wels->FlushFrame(planes, &info);
    if (state != dsErrorFree) return -1;
    if (info.iBufferStatus != 1) return 0;
    auto& p = info.UsrData.sSystemBuffer;
    if (p.iFormat != videoFormatI420) return -1;
    frame = {{planes[0], planes[1], planes[2]},
             {p.iStride[0], p.iStride[1], p.iStride[1]},
             p.iWidth, p.iHeight, 8, 1, int64_t(info.uiOutYuvTimeStamp), 0};
    return 1;
  }
#endif
#ifdef HEIF_FFMPEG
  AVCodecContext* ctx = nullptr;
  AVPacket* pkt = nullptr;
  AVFrame* pic = nullptr;
  int ffmpeg(const uint8_t* data, int len, int64_t id, Frame& frame) {
    // av_new_packet provides FFmpeg's required zero padding.
    if (data) {
      if (av_new_packet(pkt, len) < 0) return -1;
      std::memcpy(pkt->data, data, len);
      pkt->pts = id;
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
    // frame_mbs_only_flag alone cannot distinguish a progressive picture
    // in an interlace-capable stream from a pair of timed fields.
#ifdef AV_FRAME_FLAG_INTERLACED
    const bool interlaced = pic->flags & AV_FRAME_FLAG_INTERLACED;
    const bool top = pic->flags & AV_FRAME_FLAG_TOP_FIELD_FIRST;
#else
    const bool interlaced = pic->interlaced_frame;
    const bool top = pic->top_field_first;
#endif
    frame = {{pic->data[0], pic->data[1], pic->data[2]},
             {pic->linesize[0], pic->linesize[1], pic->linesize[2]},
             pic->width, pic->height, depth, chroma, pic->pts,
             interlaced ? (top ? 1 : 2) : 0};
    return 1;
  }
#endif
  bool draining = false;
  ~Decoder() {
#ifdef HEIF_FFMPEG
    av_frame_free(&pic);
    av_packet_free(&pkt);
    avcodec_free_context(&ctx);
#endif
#ifdef HEIF_OPENH264
    if (wels) {
      wels->Uninitialize();
      WelsDestroyDecoder(wels);
    }
#endif
  }
  bool open(int ff, int threads, int delay) {
#ifdef HEIF_FFMPEG
    if (ff) {
      const auto* codec = avcodec_find_decoder_by_name("h264");
      if (!codec) return false;
      ctx = avcodec_alloc_context3(codec);
      pkt = av_packet_alloc();
      pic = av_frame_alloc();
      if (!ctx || !pkt || !pic) return false;
      ctx->max_pixels = 64 << 20;
      ctx->thread_count = threads;
      ctx->thread_type = FF_THREAD_SLICE;
      // Like AVCodecParameters::video_delay after demuxer probing. A raw
      // decoder can otherwise release a reference before the first B-pair
      // reveals the stream's reorder depth when the SPS omits it.
      ctx->has_b_frames = delay;
      ctx->err_recognition = AV_EF_EXPLODE;
      return avcodec_open2(ctx, codec, nullptr) == 0;
    }
#endif
#ifdef HEIF_OPENH264
    if (!ff) {
      SDecodingParam options{};
      options.sVideoProperty.eVideoBsType = VIDEO_BITSTREAM_AVC;
      options.eEcActiveIdc = ERROR_CON_DISABLE;
      return WelsCreateDecoder(&wels) == 0 && wels && wels->Initialize(&options) == 0;
    }
#endif
    (void)ff;
    (void)threads;
    (void)delay;
    return false;
  }
};
}  // namespace

extern "C" const char* heif_rs_avc_version(int ff) {
#ifdef HEIF_FFMPEG
  if (ff && avcodec_find_decoder_by_name("h264")) return AV_STRINGIFY(LIBAVCODEC_VERSION);
#endif
#ifdef HEIF_OPENH264
  if (!ff) {
    struct Version {
      char text[48];
      Version() {
        auto v = WelsGetCodecVersion();
        std::snprintf(text, sizeof(text), "%u.%u.%u", v.uMajor, v.uMinor, v.uRevision);
      }
    };
    static const Version version;
    return version.text;
  }
#endif
  (void)ff;
  return nullptr;
}

extern "C" Decoder* heif_rs_avc_decoder(int ff, int threads, int delay) {
  auto* d = new (std::nothrow) Decoder;
  if (d && d->open(ff, threads, delay)) return d;
  delete d;
  return nullptr;
}

extern "C" void heif_rs_avc_close(Decoder* d) { delete d; }

extern "C" int heif_rs_avc_decode(Decoder* d, const uint8_t* data, int len,
                                    int64_t id, Frame* frame) {
#ifdef HEIF_OPENH264
  if (d->wels) return d->openh264(data, len, id, *frame);
#endif
#ifdef HEIF_FFMPEG
  return d->ffmpeg(data, len, id, *frame);
#else
  (void)d; (void)data; (void)len; (void)id; (void)frame;
  return -1;
#endif
}

#ifdef HEIF_X264
namespace {
using namespace x264_api;
struct Parameter {
  const char *name, *value;
};
struct Config {
  int w, h, depth, chroma, full, primaries, transfer, matrix;
  int visible_w, visible_h;
  int quality, lossless, keyint, bframes, fps_num, fps_den, still, b_subpartitions;
  const char *preset, *tune;
  const Parameter* parameters;
  size_t count;
};
struct Encoder {
  x264_t* ctx = nullptr;
  x264_param_t p{};
  ~Encoder() {
    if (ctx) x264_encoder_close(ctx);
    x264_param_cleanup(&p);
  }
  bool open(const Config& c, int& bad_option) {
    if (x264_param_default_preset(&p, c.preset, c.tune)) return false;
    p.i_bitdepth = c.depth;
    // Match the upstream plugin's tool restrictions before setting chroma.
    if (x264_param_apply_profile(&p, c.depth == 8 ? "main" : "high10")) return false;
    p.i_fps_num = c.fps_num;
    p.i_fps_den = c.fps_den;
    p.i_frame_total = c.still;
    p.i_threads = 1;
    if (!c.still) {
      p.i_keyint_max = c.keyint;
      if (c.keyint == 1) p.i_keyint_min = 1;
      p.i_bframe = c.bframes;
      if (c.bframes) {
        if (!c.b_subpartitions) p.analyse.inter &= ~X264_ANALYSE_BSUB16x16;
        p.i_bframe_adaptive = X264_B_ADAPT_NONE;
        p.i_bframe_pyramid = X264_B_PYRAMID_NONE;
      }
    }
    const int formats[] = {X264_CSP_I400, X264_CSP_I420, X264_CSP_I422, X264_CSP_I444};
    p.i_csp = formats[c.chroma] | (c.depth == 10 ? X264_CSP_HIGH_DEPTH : 0);
    p.b_repeat_headers = 1;
    p.vui.b_fullrange = c.full;
    p.vui.i_colorprim = c.primaries;
    p.vui.i_transfer = c.transfer;
    p.vui.i_colmatrix = c.matrix;
    x264_param_parse(&p, "aq-mode", "1");
    x264_param_parse(&p, "psy-rd", "1.0");
    if (!c.count) {
      // The original Rust convenience API guarantees actual lossless mode.
      p.rc.f_rf_constant = float(100 - c.quality) / 2;
      if (c.lossless) {
        p.rc.i_rc_method = X264_RC_CQP;
        p.rc.i_qp_constant = 0;
      }
    }
    for (size_t i = 0; i < c.count; ++i) {
      const auto& setting = c.parameters[i];
      const char* key = setting.name;
      if (!std::strncmp(key, "x264:", 5)) {
        if (x264_param_parse(&p, key + 5, setting.value) < 0) {
          bad_option = 1;
          return false;
        }
      } else {
        // libheif normalizes these to validated decimal integers. The
        // advertised tu-intra-depth has no x264 encoder operation.
        const int value = std::atoi(setting.value);
        if (!std::strcmp(key, "quality")) p.rc.f_rf_constant = float(100 - value) / 2;
        if (!std::strcmp(key, "lossless") && value) p.rc.i_qp_constant = 0;
        if (!std::strcmp(key, "complexity") && value >= 60) {
          // Match the plugin's best-effort attempts, including on builds
          // where neither of these options is available.
          x264_param_parse(&p, "rd-refine", "1");
          x264_param_parse(&p, "rd", "6");
        }
      }
    }
    // Check the final state, after aliasing options such as crop_rect and
    // crop-rect have been resolved. Only padding may be cropped away.
    const auto& r = p.crop_rect;
    if (r.i_left < 0 || r.i_top < 0 || r.i_right < 0 || r.i_bottom < 0 ||
        int64_t(r.i_left) + r.i_right > c.w - c.visible_w ||
        int64_t(r.i_top) + r.i_bottom > c.h - c.visible_h) {
      bad_option = 2;
      return false;
    }
    // Interlaced input is a woven frame in the same planar layout. x264
    // handles the field split. Both interlaced modes use pairs of macroblock
    // rows, even when fake-interlaced encodes progressive pictures.
    const bool fields = p.b_interlaced || p.b_fake_interlaced;
    const int rows = fields ? 32 : 16;
    const int64_t coded_h = (int64_t(c.h) + rows - 1) / rows * rows;
    const int64_t coded_w = (int64_t(c.w) + 15) / 16 * 16;
    if (p.i_bitdepth != c.depth ||
        p.i_csp != (formats[c.chroma] | (c.depth == 10 ? X264_CSP_HIGH_DEPTH : 0)) ||
        coded_h * coded_w > (64 << 20)) {
      bad_option = 3;
      return false;
    }
    // Encoder options are in-memory only. Do not open stats, matrix,
    // reconstruction or OpenCL cache files as a side effect of encoding.
    if (p.rc.b_stat_read || p.rc.b_stat_write || p.psz_cqm_file || p.psz_dump_yuv || p.b_opencl) {
      bad_option = 1;
      return false;
    }
    // libheif fixes size and length-prefixed framing after applying options.
    p.i_width = c.w;
    p.i_height = c.h;
    p.b_annexb = 0;
    p.i_log_level = X264_LOG_NONE;
    ctx = x264_encoder_open(&p);
    return ctx != nullptr;
  }
};
}  // namespace

extern "C" Encoder* heif_rs_avc_encoder(const Config* c, int* bad_option) {
  auto* e = new (std::nothrow) Encoder;
  if (e && e->open(*c, *bad_option)) return e;
  delete e;
  return nullptr;
}
extern "C" void heif_rs_avc_free(Encoder* e) { delete e; }

// Sequences may signal SPS/PPS just once in avcC. In still mode libheif
// requires the access unit itself to supply them.
extern "C" int heif_rs_avc_headers(Encoder* e, const uint8_t** data) {
  if (e->p.b_repeat_headers) return 0;
  x264_nal_t* nals = nullptr;
  int count = 0;
  int bytes = x264_encoder_headers(e->ctx, &nals, &count);
  if (bytes <= 0 || count <= 0 || !nals || !nals[0].p_payload) return -1;
  *data = nals[0].p_payload;
  return bytes;
}

// Submit a single packed frame or drain one delayed access unit. x264
// borrows the caller's input only until x264_encoder_encode returns.
extern "C" int heif_rs_avc_encode(Encoder* e, const uint8_t* src, size_t len,
                                    int64_t id, const uint8_t** data, int64_t* out_id) {
  auto& p = e->p;
  x264_picture_t in, out;
  x264_picture_init(&in);
  in.i_pts = id;
  if (src) {
    in.img.i_csp = p.i_csp;
    int cs = p.i_csp & X264_CSP_MASK;
    in.img.i_plane = cs == X264_CSP_I400 ? 1 : 3;
    auto* plane = src;
    for (int i = 0; i < in.img.i_plane; ++i) {
      int sx = i && cs != X264_CSP_I444 ? 2 : 1;
      int sy = i && cs == X264_CSP_I420 ? 2 : 1;
      in.img.i_stride[i] = (p.i_width / sx) * (p.i_bitdepth == 10 ? 2 : 1);
      const size_t size = size_t(in.img.i_stride[i]) * (p.i_height / sy);
      if (size > len) return -1;
      in.img.plane[i] = const_cast<uint8_t*>(plane);
      plane += size;
      len -= size;
    }
  }
  if (len != 0) return -1;
  x264_nal_t* nals = nullptr;
  int count = 0;
  int bytes = x264_encoder_encode(e->ctx, &nals, &count, src ? &in : nullptr, &out);
  if (!src && bytes == 0) {
    // Frame-threaded x264 may need more than one flush call.
    int remaining = x264_encoder_maximum_delayed_frames(e->ctx);
    while (remaining-- > 0 && bytes == 0 && x264_encoder_delayed_frames(e->ctx))
      bytes = x264_encoder_encode(e->ctx, &nals, &count, nullptr, &out);
  }
  if (bytes <= 0) return bytes;
  if (count <= 0 || !nals || !nals[0].p_payload) return -1;
  *data = nals[0].p_payload;
  *out_id = out.i_pts;
  return bytes;
}
#endif
