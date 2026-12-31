// SPDX-License-Identifier: LGPL-3.0-or-later
#include <openjpeg.h>
#include <algorithm>
#include <cstdint>
#include <cstring>
#include <memory>

#ifdef HEIF_OPENJPH
#include <mutex>
#include <openjph/ojph_mem.h>
#include <openjph/ojph_file.h>
#include <openjph/ojph_codestream.h>
#include <openjph/ojph_params.h>
#endif
#ifdef HEIF_FFMPEG
extern "C" {
#include <libavcodec/avcodec.h>
#include <libavutil/pixdesc.h>
}
#endif

namespace {
struct Layout {
  uint32_t w, h, depth, planes, dx, dy, signed_index;
  uint32_t ox, oy, tx, ty, discard, layers;
  uint32_t sx(uint32_t i) const { return i ? dx : 1; }
  uint32_t sy(uint32_t i) const { return i ? dy : 1; }
  uint32_t samples(uint32_t start, uint32_t length, uint32_t separation) const {
    const uint64_t step = uint64_t(separation) << discard;
    return uint32_t((start + length + step - 1) / step - (start + step - 1) / step);
  }
  uint32_t width(uint32_t i) const { return samples(ox, w, sx(i)); }
  uint32_t height(uint32_t i) const { return samples(oy, h, sy(i)); }
  size_t bytes() const {
    size_t n = 0;
    for (uint32_t i = 0; i < planes; i++) n += size_t(width(i)) * height(i);
    return n * (depth > 8 ? 2 : 1);
  }
  int32_t read(const uint8_t*& src) const {
    int32_t v = *src++;
    if (depth > 8) v |= int32_t(*src++) << 8;
    return v;
  }
  void write(uint8_t*& dst, uint32_t v) const {
    *dst++ = uint8_t(v);
    if (depth > 8) *dst++ = uint8_t(v >> 8);
  }
};
struct Options {
  uint32_t ht, lossless, quality, levels, progression, tw, th, bw, bh, tlm, parts;
  const char* comment;
};

// OpenJPEG may seek backwards to patch a tile length. Keep the position,
// high water mark and buffer bound distinct, including on failed seeks.
struct Buffer {
  const uint8_t* input;
  uint8_t* output;
  size_t limit;
  size_t pos = 0, used = 0;
  static OPJ_SIZE_T read(void* ptr, OPJ_SIZE_T n, void* user) {
    auto& b = *static_cast<Buffer*>(user);
    n = std::min(n, b.limit - b.pos);
    if (!n) return OPJ_SIZE_T(-1);
    std::memcpy(ptr, b.input + b.pos, n);
    b.pos += n;
    return n;
  }
  static OPJ_SIZE_T write(void* ptr, OPJ_SIZE_T n, void* user) {
    auto& b = *static_cast<Buffer*>(user);
    if (n > b.limit - b.pos) return OPJ_SIZE_T(-1);
    std::memcpy(b.output + b.pos, ptr, n);
    b.pos += n;
    b.used = std::max(b.used, b.pos);
    return n;
  }
  static OPJ_BOOL seek(OPJ_OFF_T n, void* user) {
    auto& b = *static_cast<Buffer*>(user);
    if (n < 0 || uint64_t(n) > b.limit) return OPJ_FALSE;
    if (b.output && size_t(n) > b.used) {
      std::memset(b.output + b.used, 0, size_t(n) - b.used);
      b.used = size_t(n);
    }
    b.pos = size_t(n);
    return OPJ_TRUE;
  }
  static OPJ_OFF_T skip(OPJ_OFF_T n, void* user) {
    auto& b = *static_cast<Buffer*>(user);
    if (n < -OPJ_OFF_T(b.pos) || n > OPJ_OFF_T(b.limit - b.pos)) return -1;
    return seek(OPJ_OFF_T(b.pos) + n, user) ? n : -1;
  }
  auto stream() {
    std::unique_ptr<opj_stream_t, decltype(&opj_stream_destroy)> s(
        opj_stream_default_create(input != nullptr), opj_stream_destroy);
    if (s) {
      opj_stream_set_user_data(s.get(), this, nullptr);
      opj_stream_set_user_data_length(s.get(), limit);
      if (input)
        opj_stream_set_read_function(s.get(), read);
      else
        opj_stream_set_write_function(s.get(), write);
      opj_stream_set_skip_function(s.get(), skip);
      opj_stream_set_seek_function(s.get(), seek);
    }
    return s;
  }
};
using Image = std::unique_ptr<opj_image_t, decltype(&opj_image_destroy)>;
using Codec = std::unique_ptr<opj_codec_t, decltype(&opj_destroy_codec)>;

bool decode_opj(const Layout& l, Buffer& b, uint8_t* dst, bool verify = false) {
  const uint8_t* candidate = dst;
  Codec codec(opj_create_decompress(OPJ_CODEC_J2K), opj_destroy_codec);
  auto s = b.stream();
  opj_dparameters_t p;
  opj_set_default_decoder_parameters(&p);
  p.cp_reduce = l.discard;
  p.cp_layer = l.layers;
  if (!codec || !s || !opj_setup_decoder(codec.get(), &p) ||
      !opj_decoder_set_strict_mode(codec.get(), OPJ_TRUE))
    return false;
  opj_image_t* raw = nullptr;
  auto ok = opj_read_header(s.get(), codec.get(), &raw);
  Image img(raw, opj_image_destroy);
  if (!ok || !img || img->numcomps != l.planes || img->x0 != l.ox || img->y0 != l.oy ||
      img->x1 != l.ox + l.w || img->y1 != l.oy + l.h)
    return false;
  // Recalculate both rounded endpoints at the selected resolution.
  if (l.discard && !opj_set_decode_area(codec.get(), img.get(), 0, 0, 0, 0)) return false;
  if (!opj_decode(codec.get(), s.get(), img.get()) || !opj_end_decompress(codec.get(), s.get()) ||
      img->numcomps != l.planes)
    return false;
  for (uint32_t i = 0; i < l.planes; i++) {
    const auto& c = img->comps[i];
    if (!c.data || c.factor != l.discard || c.sgnd != l.signed_index || c.prec != l.depth || c.w != l.width(i) || c.h != l.height(i) ||
        c.dx != l.sx(i) || c.dy != l.sy(i))
      return false;
    for (size_t k = 0; k < size_t(c.w) * c.h; k++) {
      const uint32_t bias = l.signed_index ? 1u << (l.depth - 1) : 0;
      if (uint32_t(c.data[k]) + bias >= (1u << l.depth)) return false;
      if (verify) {
        if (l.read(candidate) != c.data[k]) return false;
      } else {
        l.write(dst, uint32_t(c.data[k]) & ((1u << l.depth) - 1));
      }
    }
  }
  return true;
}

size_t encode_opj(const Layout& l, const Options& o, const uint8_t* src, Buffer& b) {
  opj_image_cmptparm_t comps[3] = {};
  for (uint32_t i = 0; i < l.planes; i++) {
    auto& c = comps[i];
    c.w = l.width(i);
    c.h = l.height(i);
    c.dx = l.sx(i);
    c.dy = l.sy(i);
    c.prec = l.depth;
  }
  Image img(opj_image_create(l.planes, comps, l.planes == 1 ? OPJ_CLRSPC_GRAY : OPJ_CLRSPC_SYCC),
            opj_image_destroy);
  if (!img) return 0;
  img->x1 = l.w;
  img->y1 = l.h;
  for (uint32_t i = 0; i < l.planes; i++) {
    auto& c = img->comps[i];
    for (size_t k = 0; k < size_t(c.w) * c.h; k++) c.data[k] = l.read(src);
  }
  opj_cparameters_t p;
  opj_set_default_encoder_parameters(&p);
  p.numresolution = int(o.levels + 1);
  p.cp_disto_alloc = 1;
  p.tcp_numlayers = 1;
  p.irreversible = !o.lossless;
  p.tcp_rates[0] = o.lossless ? 0 : float(1 + (100 - o.quality) / 2);
  p.tcp_mct = 0;
  Codec codec(opj_create_compress(OPJ_CODEC_J2K), opj_destroy_codec);
  auto s = b.stream();
  if (!codec || !s || !opj_setup_encoder(codec.get(), &p, img.get()) ||
      !opj_start_compress(codec.get(), img.get(), s.get()) || !opj_encode(codec.get(), s.get()) ||
      !opj_end_compress(codec.get(), s.get()))
    return 0;
  return b.used;
}

#ifdef HEIF_OPENJPH
size_t encode_ht(const Layout& l, const Options& o, const uint8_t* src, Buffer& b) {
  // OpenJPH 0.21.2 lazily writes shared transform pointers in the
  // constructor and VLC tables during write_headers(). Let one stream
  // finish setup before any other one starts. Exceptions leave it retryable.
  static std::mutex init_mutex;
  static bool ready = false;
  std::unique_lock guard(init_mutex);
  if (ready) guard.unlock();

  ojph::mem_outfile file;
  file.open();
  ojph::codestream stream;
  stream.set_planar(true);
  auto siz = stream.access_siz();
  siz.set_image_extent(ojph::point(l.ox + l.w, l.oy + l.h));
  siz.set_num_components(l.planes);
  for (uint32_t i = 0; i < l.planes; i++)
    siz.set_component(i, ojph::point(l.sx(i), l.sy(i)), l.depth, false);
  siz.set_image_offset(ojph::point(l.ox, l.oy));
  siz.set_tile_offset(ojph::point(l.tx, l.ty));
  siz.set_tile_size(ojph::size(o.tw, o.th));
  auto cod = stream.access_cod();
  cod.set_color_transform(false);
  cod.set_reversible(o.lossless != 0);
  cod.set_num_decomposition(o.levels);
  const char* orders[] = {"LRCP", "RLCP", "RPCL", "PCRL", "CPRL"};
  cod.set_progression_order(orders[o.progression]);
  cod.set_block_dims(o.bw, o.bh);
  stream.request_tlm_marker(o.tlm != 0);
  stream.set_tilepart_divisions(o.parts & 1, o.parts & 2);
  ojph::comment_exchange comment;
  if (o.comment) comment.set_string(o.comment);
  stream.write_headers(&file, &comment, o.comment ? 1 : 0);
  if (guard.owns_lock()) {
    ready = true;
    guard.unlock();
  }
  ojph::ui32 next = 0;
  auto* line = stream.exchange(nullptr, next);
  for (uint32_t i = 0; i < l.planes; i++) {
    for (uint32_t y = 0; y < l.height(i); y++) {
      if (next != i || !line || !line->i32 || line->size != l.width(i)) return 0;
      for (uint32_t x = 0; x < l.width(i); x++) line->i32[x] = l.read(src);
      line = stream.exchange(line, next);
    }
  }
  stream.flush();
  auto len = file.tell();
  if (len <= 0 || uint64_t(len) > b.limit) return 0;
  std::memcpy(b.output, file.get_data(), size_t(len));
  return size_t(len);
}
#endif

#ifdef HEIF_FFMPEG
struct AvState {
  AVCodecContext* ctx;
  AVPacket* pkt = av_packet_alloc();
  AVFrame* frame = av_frame_alloc();
  ~AvState() {
    av_frame_free(&frame);
    av_packet_free(&pkt);
    avcodec_free_context(&ctx);
  }
};
bool decode_ff(const Layout& l, const uint8_t* src, size_t len, uint8_t* dst) {
  const auto* decoder = avcodec_find_decoder_by_name("jpeg2000");
  if (!decoder) return false;
  AvState state{avcodec_alloc_context3(decoder)};
  auto* ctx = state.ctx;
  auto* f = state.frame;
  if (!ctx || !f || !state.pkt) return false;
  ctx->thread_count = 1;
  ctx->max_pixels = 64 << 20;
  ctx->err_recognition = AV_EF_EXPLODE;
  if (avcodec_open2(ctx, decoder, nullptr) < 0 || av_new_packet(state.pkt, int(len)) < 0)
    return false;
  std::memcpy(state.pkt->data, src, len);
  if (avcodec_send_packet(ctx, state.pkt) < 0 || avcodec_receive_frame(ctx, f) < 0 ||
      f->decode_error_flags || f->width != int(l.w) || f->height != int(l.h))
    return false;
  const auto* d = av_pix_fmt_desc_get(AVPixelFormat(f->format));
  if (!d || d->nb_components != l.planes ||
      (d->flags & (AV_PIX_FMT_FLAG_PAL | AV_PIX_FMT_FLAG_BITSTREAM | AV_PIX_FMT_FLAG_HWACCEL)))
    return false;
  if (l.planes == 3 && ((1u << d->log2_chroma_w) != l.dx || (1u << d->log2_chroma_h) != l.dy))
    return false;
  // Raw 4:4:4 can arrive packed as RGB24/48. COD has no MCT and the
  // HEIF profile supplies the meaning of components, in original order.
  for (uint32_t i = 0; i < l.planes; i++) {
    const auto& c = d->comp[i];
    int bytes = (c.depth + 7) / 8;
    if (c.depth < int(l.depth) || c.depth > 16 || c.shift || c.offset < 0 ||
        c.step < c.offset + bytes || !f->data[c.plane] ||
        f->linesize[c.plane] < int(l.width(i)) * c.step)
      return false;
    for (uint32_t y = 0; y < l.height(i); y++) {
      const uint8_t* row = f->data[c.plane] + size_t(y) * f->linesize[c.plane];
      for (uint32_t x = 0; x < l.width(i); x++) {
        const auto* p = row + c.offset + size_t(x) * c.step;
        uint32_t v = p[0];
        if (bytes == 2)
          v = (d->flags & AV_PIX_FMT_FLAG_BE) ? (v << 8) | p[1] : v | (uint32_t(p[1]) << 8);
        l.write(dst, v >> (c.depth - l.depth));
      }
    }
  }
  return true;
}
#endif
}  // namespace

extern "C" const char* heif_rs_j2k_version(int ff) {
  if (!ff) return opj_version();
#ifdef HEIF_FFMPEG
  if (avcodec_find_decoder_by_name("jpeg2000")) return AV_STRINGIFY(LIBAVCODEC_VERSION);
#endif
  return nullptr;
}

extern "C" int heif_rs_j2k_decode(const Layout* l, const uint8_t* src, size_t len, uint8_t* dst,
                                  size_t size, int ff, int ht, int reversible) {
  if (l->bytes() != size) return 0;
  if (ff) {
#if !defined(HEIF_FFMPEG) || LIBAVCODEC_VERSION_MAJOR < 61
    if (ht) return -1;
#endif
#ifdef HEIF_FFMPEG
    if (!decode_ff(*l, src, len, dst)) return 0;
    // FFmpeg 7.1 can report success after a bad HT cleanup segment.
    // For reversible HT, compare directly with the OpenJPEG planes.
    // Never replace FFmpeg output or publish a divergent reconstruction.
    if (ht && reversible) {
      Buffer check{src, nullptr, len};
      if (!decode_opj(*l, check, dst, true)) return -2;
    }
    return 1;
#else
    (void)reversible;
    return -1;
#endif
  }
  Buffer buffer{src, nullptr, len};
  return decode_opj(*l, buffer, dst);
}

extern "C" size_t heif_rs_j2k_encode(const Layout* l, const Options* o, const uint8_t* src,
                                     size_t len, uint8_t* dst, size_t capacity) {
  if (l->bytes() != len) return 0;
  Buffer buffer{nullptr, dst, capacity};
  if (!o->ht) return encode_opj(*l, *o, src, buffer);
#ifdef HEIF_OPENJPH
  try {
    return encode_ht(*l, *o, src, buffer);
  } catch (...) {
    return 0;
  }
#else
  return 0;
#endif
}
