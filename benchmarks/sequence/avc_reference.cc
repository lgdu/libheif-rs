// SPDX-License-Identifier: LGPL-3.0-or-later
// One native libheif operation per process. The only pixel input is a
// deterministic planar fixture in "raw". No Rust codec is linked here.
#include <libheif/heif.h>
#include <libheif/heif_sequences.h>

#include <array>
#include <charconv>
#include <cstdint>
#include <cstdlib>
#include <fstream>
#include <iostream>
#include <memory>
#include <sstream>
#include <stdexcept>
#include <string>
#include <string_view>

namespace {
using namespace std::literals;
constexpr auto avc = heif_compression_AVC;
constexpr std::array channels = {heif_channel_Y, heif_channel_Cb, heif_channel_Cr};

void check(heif_error e) {
  if (e.code)
    throw std::runtime_error(std::to_string(e.code) + "/" + std::to_string(e.subcode) + " " +
                             e.message);
}

template <class T, class D>
auto hold(T* ptr, D release) {
  if (!ptr) throw std::runtime_error("null libheif object");
  return std::unique_ptr<T, D>(ptr, release);
}

int number(std::string_view s, int min, int max) {
  int i;
  auto end = s.data() + s.size();
  auto result = std::from_chars(s.data(), end, i);
  if (result.ec != std::errc{} || result.ptr != end || i < min || i > max)
    throw std::runtime_error("invalid number: " + std::string(s));
  return i;
}

auto load(std::ifstream& in, int w, int h, int chroma, int depth) {
  heif_image* img = nullptr;
  check(heif_image_create(w, h, chroma ? heif_colorspace_YCbCr : heif_colorspace_monochrome,
                          chroma ? static_cast<heif_chroma>(chroma) : heif_chroma_monochrome, &img));
  auto image = hold(img, heif_image_release);
  auto nclx = hold(heif_nclx_color_profile_alloc(), heif_nclx_color_profile_free);
  nclx->color_primaries = static_cast<heif_color_primaries>(1);
  nclx->transfer_characteristics = static_cast<heif_transfer_characteristics>(13);
  nclx->matrix_coefficients = static_cast<heif_matrix_coefficients>(6);
  nclx->full_range_flag = 1;
  check(heif_image_set_nclx_color_profile(img, nclx.get()));
  for (auto c : channels) {
    if (c != heif_channel_Y && !chroma) break;
    const int width = c == heif_channel_Y || chroma == 3 ? w : (w + 1) / 2;
    const int height = c == heif_channel_Y || chroma != 1 ? h : (h + 1) / 2;
    check(heif_image_add_plane(img, c, width, height, depth));
    size_t stride = 0;
    auto* plane = heif_image_get_plane2(img, c, &stride);
    if (!plane) throw std::runtime_error("missing input plane");
    for (int y = 0; y < height; y++)
      in.read(reinterpret_cast<char*>(plane + y * stride), width * (depth == 8 ? 1 : 2));
    if (!in) throw std::runtime_error("short input");
  }
  return image;
}

void encode(heif_context* ctx, int argc, char** args) {
  const bool movie = args[2] == "movie"sv;
  const std::string_view mode = args[3], quality = args[8];
  const int width = number(args[4], 1, 8192), height = number(args[5], 1, 8192);
  const int chroma = number(args[6], 0, 3), depth = number(args[7], 8, 12);
  std::ifstream in("raw", std::ios::binary);
  heif_encoder* e = nullptr;
  check(heif_context_get_encoder_for_format(ctx, avc, &e));
  auto encoder = hold(e, heif_encoder_release);
  auto param = [&](const char* k, const char* v) { check(heif_encoder_set_parameter_string(e, k, v)); };
  param("x264:threads", "1");
  if (chroma) param("chroma", chroma == 1 ? "420" : chroma == 2 ? "422" : "444");
  if (quality == "lossless" || quality == "flag") {
    // Keep the native flag separately testable. The upstream plugin sets
    // i_qp_constant but leaves the default CRF rate control active.
    check(heif_encoder_set_lossless(e, 1));
    if (quality == "lossless") param("x264:qp", "0");
  } else if (quality != "default") {
    check(heif_encoder_set_lossy_quality(e, number(quality, 0, 100)));
  }
  if (movie) {
    auto opts = hold(heif_sequence_encoding_options_alloc(), heif_sequence_encoding_options_release);
    opts->keyframe_distance_max = argc > 12 ? number(args[12], 1, 100000) : 6;
    if (mode == "intra") {
      opts->gop_structure = heif_sequence_gop_structure_intra_only;
    } else if (mode == "p") {
      opts->gop_structure = heif_sequence_gop_structure_lowdelay;
    } else if (mode == "b" || mode == "b-safe") {
      opts->gop_structure = heif_sequence_gop_structure_unrestricted;
      param("x264:bframes", "2");
      param("x264:b-adapt", "0");
      param("x264:b-pyramid", "0");
      if (mode == "b-safe") param("x264:partitions", "i4x4,i8x8,p8x8");
      // The harness runs each job in its own temporary directory. Keep the
      // encoder reconstruction independent of both decoder plugins.
      const char* dump = std::getenv("AVC_COMPARE_RECONSTRUCTION");
      if (dump && dump == "1"sv && width == 96 && height == 64 && chroma == 1 && depth == 8)
        param("x264:dump-yuv", "recon.yuv");
    } else {
      throw std::runtime_error("unknown GOP");
    }
    auto track_opts = hold(heif_track_options_alloc(), heif_track_options_release);
    heif_track_options_set_timescale(track_opts.get(), 1000);
    heif_context_set_number_of_sequence_repetitions(ctx, argc > 11 ? number(args[11], 1, 64) : 1);
    heif_track* t = nullptr;
    check(heif_context_add_visual_sequence_track(ctx, width, height, heif_track_type_image_sequence,
                                                 track_opts.get(), opts.get(), &t));
    auto track = hold(t, heif_track_release);
    std::istringstream durations(argc > 10 ? args[10] : "100,250,400");
    std::string duration;
    unsigned count = 0;
    while (std::getline(durations, duration, ',')) {
      if (++count > 1024) throw std::runtime_error("too many durations");
      auto image = load(in, width, height, chroma, depth);
      heif_image_set_duration(image.get(), number(duration, 1, 1000000));
      check(heif_track_encode_sequence_image(t, image.get(), e, opts.get()));
    }
    if (!count) throw std::runtime_error("no durations");
    check(heif_track_encode_end_of_sequence(t, e));
  } else {
    auto image = load(in, width, height, chroma, depth);
    check(heif_context_encode_image(ctx, image.get(), e, nullptr, nullptr));
  }
  if (in.peek() != EOF) throw std::runtime_error("trailing input");
  check(heif_context_write_to_file(ctx, args[9]));
}

void dump(heif_image* image, bool movie, std::ofstream& out) {
  auto word = [&](uint32_t v) {
    for (int i = 0; i < 4; i++) out.put(static_cast<char>(v >> (8 * i)));
  };
  auto cs = heif_image_get_colorspace(image);
  if (cs != heif_colorspace_monochrome && cs != heif_colorspace_YCbCr)
    throw std::runtime_error("output colorspace");
  auto depth = heif_image_get_bits_per_pixel_range(image, heif_channel_Y);
  word(heif_image_get_primary_width(image));
  word(heif_image_get_primary_height(image));
  word(cs == heif_colorspace_monochrome ? 0 : heif_image_get_chroma_format(image));
  word(depth);
  word(movie ? heif_image_get_duration(image) : 0);
  for (auto c : channels) {
    if (cs == heif_colorspace_monochrome && c != heif_channel_Y) break;
    auto width = heif_image_get_width(image, c), height = heif_image_get_height(image, c);
    size_t stride = 0;
    auto* data = heif_image_get_plane_readonly2(image, c, &stride);
    if (!data || heif_image_get_bits_per_pixel_range(image, c) != depth)
      throw std::runtime_error("output components");
    for (int y = 0; y < height; y++)
      out.write(reinterpret_cast<const char*>(data + y * stride), width * (depth > 8 ? 2 : 1));
  }
  if (!out) throw std::runtime_error("write");
}

void decode(heif_context* ctx, char** args) {
  const heif_decoder_descriptor* decoders[32];
  int count = heif_get_decoder_descriptors(avc, decoders, 32);
  bool available = false;
  for (int i = 0; i < count; i++)
    available |= std::string_view(args[3]) == heif_decoder_descriptor_get_id_name(decoders[i]);
  if (!available) throw std::runtime_error("requested AVC decoder unavailable");
  check(heif_context_read_from_file(ctx, args[4], nullptr));
  auto opts = hold(heif_decoding_options_alloc(), heif_decoding_options_free);
  opts->decoder_id = args[3];
  opts->num_codec_threads = 1;
  opts->output_image_nclx_profile_passthrough = 1;
  std::ofstream out(args[5], std::ios::binary);
  out.exceptions(std::ios::badbit | std::ios::failbit);
  if (args[2] == "movie"sv) {
    auto track = hold(heif_context_get_track(ctx, 0), heif_track_release);
    for (unsigned i = 0; i <= 65536; i++) {
      heif_image* img = nullptr;
      auto err = heif_track_decode_next_image(track.get(), &img, heif_colorspace_undefined,
                                              heif_chroma_undefined, opts.get());
      if (err.code == heif_error_End_of_sequence) return;
      check(err);
      auto pic = hold(img, heif_image_release);
      dump(img, true, out);
    }
    throw std::runtime_error("too many decoded frames");
  }
  heif_image_handle* h = nullptr;
  check(heif_context_get_primary_image_handle(ctx, &h));
  auto handle = hold(h, heif_image_handle_release);
  heif_image* img = nullptr;
  check(heif_decode_image(h, &img, heif_colorspace_undefined, heif_chroma_undefined, opts.get()));
  auto pic = hold(img, heif_image_release);
  dump(img, false, out);
}

void describe() {
  std::cout << "libheif " << heif_get_version() << "\n";
  const heif_decoder_descriptor* d[32];
  int n = heif_get_decoder_descriptors(avc, d, 32);
  bool ffmpeg = false, openh264 = false, x264 = false;
  for (int i = 0; i < n; i++) {
    const std::string_view id = heif_decoder_descriptor_get_id_name(d[i]);
    std::cout << "avc " << id << " " << heif_decoder_descriptor_get_name(d[i]) << "\n";
    ffmpeg |= id == "ffmpeg";
    openh264 |= id == "openh264";
  }
  const heif_encoder_descriptor* e[32];
  n = heif_get_encoder_descriptors(avc, nullptr, e, 32);
  for (int i = 0; i < n; i++) {
    const std::string_view id = heif_encoder_descriptor_get_id_name(e[i]);
    std::cout << "avc " << id << " " << heif_encoder_descriptor_get_name(e[i]) << "\n";
    x264 |= id == "x264";
  }
  if (!ffmpeg || !openh264 || !x264) throw std::runtime_error("missing AVC plugin");
}
}  // namespace

int main(int argc, char** argv) try {
  check(heif_init(nullptr));
  auto ctx = hold(heif_context_alloc(), heif_context_free);
  if (argc == 1)
    describe();
  else if (argc < 3 || (argv[2] != "still"sv && argv[2] != "movie"sv))
    return 2;
  else if (argc >= 10 && argc <= 13 && argv[1] == "encode"sv)
    encode(ctx.get(), argc, argv);
  else if (argc == 6 && argv[1] == "decode"sv)
    decode(ctx.get(), argv);
  else
    return 2;
  ctx.reset();
  heif_deinit();
  return 0;
} catch (const std::exception& e) {
  std::cerr << e.what() << "\n";
  return 1;
}
