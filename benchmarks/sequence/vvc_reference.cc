// SPDX-License-Identifier: LGPL-3.0-or-later
// One native libheif operation per process. The only pixel input is a
// deterministic planar fixture in "raw" or the 48-frame RGB ramp used by
// the upstream latency regression. No Rust codec is linked here.
#include <libheif/heif.h>
#include <libheif/heif_sequences.h>

#ifdef P24_PLUGINS
#include <cstdlib>
#include <dlfcn.h>
#include <filesystem>
#endif

#include <algorithm>
#include <array>
#include <charconv>
#include <cstdint>
#include <fstream>
#include <iostream>
#include <memory>
#include <sstream>
#include <stdexcept>
#include <string>
#include <string_view>

namespace {
using namespace std::literals;
constexpr auto vvc = heif_compression_VVC;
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
  const std::string_view plugin = args[3], quality = args[8];
  if (plugin != "vvenc" && plugin != "uvg266")
    throw std::runtime_error("unknown VVC encoder");
  const int width = number(args[4], 1, 8192), height = number(args[5], 1, 8192);
  const int chroma = number(args[6], 0, 3), depth = number(args[7], 8, 12);
  std::ifstream in("raw", std::ios::binary);
  heif_encoder* e = nullptr;
  const heif_encoder_descriptor* desc = nullptr;
  if (heif_get_encoder_descriptors(vvc, args[3], &desc, 1) != 1 ||
      plugin != heif_encoder_descriptor_get_id_name(desc))
    throw std::runtime_error("requested VVC encoder unavailable");
  check(heif_context_get_encoder(ctx, desc, &e));
  auto encoder = hold(e, heif_encoder_release);
  if (quality == "lossless") {
    check(heif_encoder_set_lossless(e, 1));
  } else if (quality != "default") {
    check(heif_encoder_set_lossy_quality(e, number(quality, 0, 100)));
  }
  if (movie) {
    auto opts = hold(heif_sequence_encoding_options_alloc(), heif_sequence_encoding_options_release);
    const std::string_view mode = argc > 12 ? args[12] : "intra";
    opts->keyframe_distance_max = argc > 13 ? number(args[13], 0, 100000) : 0;
    if (mode == "intra") {
      opts->gop_structure = heif_sequence_gop_structure_intra_only;
    } else if (mode == "p") {
      opts->gop_structure = heif_sequence_gop_structure_lowdelay;
    } else if (mode == "b") {
      opts->gop_structure = heif_sequence_gop_structure_unrestricted;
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

// Recreate the input of tests/sequence_vvc_decoder_latency.cc with the
// default track options and encoder selection. Keep the file for cross-reads.
void latency(heif_context* ctx, const char* output) {
  heif_encoder* e = nullptr;
  check(heif_context_get_encoder_for_format(ctx, vvc, &e));
  auto encoder = hold(e, heif_encoder_release);
  heif_track* t = nullptr;
  check(heif_context_add_visual_sequence_track(ctx, 64, 64, heif_track_type_image_sequence,
                                               nullptr, nullptr, &t));
  auto track = hold(t, heif_track_release);
  auto opts = hold(heif_sequence_encoding_options_alloc(), heif_sequence_encoding_options_release);
  for (int i = 0; i < 48; ++i) {
    heif_image* img = nullptr;
    check(heif_image_create(64, 64, heif_colorspace_RGB, heif_chroma_interleaved_RGB, &img));
    auto image = hold(img, heif_image_release);
    check(heif_image_add_plane(img, heif_channel_interleaved, 64, 64, 8));
    size_t stride = 0;
    auto* rgb = heif_image_get_plane2(img, heif_channel_interleaved, &stride);
    if (!rgb || stride < 192) throw std::runtime_error("missing RGB plane");
    for (unsigned row = 0; row < 64; ++row)
      std::fill_n(rgb + stride * row, 192, static_cast<uint8_t>(i * 5));
    heif_image_set_duration(img, 1);
    check(heif_track_encode_sequence_image(t, img, e, opts.get()));
  }
  check(heif_track_encode_end_of_sequence(t, e));
  check(heif_context_write_to_file(ctx, output));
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

// For the latency fixture compare the exact RGB request of the upstream
// test. This mode emits packed RGB8, with no frame headers or stride bytes.
void dump_rgb(heif_image* image, std::ofstream& out) {
  if (heif_image_get_colorspace(image) != heif_colorspace_RGB ||
      heif_image_get_chroma_format(image) != heif_chroma_interleaved_RGB)
    throw std::runtime_error("unexpected RGB output format");
  size_t stride = 0;
  const auto* data = heif_image_get_plane_readonly2(image, heif_channel_interleaved, &stride);
  const size_t width = heif_image_get_primary_width(image), height = heif_image_get_primary_height(image);
  if (!data || !width || !height || width > 8192 || height > 8192 || stride < 3 * width)
    throw std::runtime_error("invalid RGB layout");
  for (size_t y = 0; y < height; ++y)
    out.write(reinterpret_cast<const char*>(data + y * stride), 3 * width);
}

void decode(heif_context* ctx, int argc, char** args) {
  const heif_decoder_descriptor* decoders[32];
  int count = heif_get_decoder_descriptors(vvc, decoders, 32);
  bool available = false;
  for (int i = 0; i < count; i++)
    available |= std::string_view(args[3]) == heif_decoder_descriptor_get_id_name(decoders[i]);
  if (!available) throw std::runtime_error("requested VVC decoder unavailable");
  check(heif_context_read_from_file(ctx, args[4], nullptr));
  auto opts = hold(heif_decoding_options_alloc(), heif_decoding_options_free);
  opts->decoder_id = args[3];
  opts->num_codec_threads = argc > 6 ? number(args[6], 1, 64) : 1;
  const bool rgb = args[2] == "rgb-movie"sv;
  if (!rgb) opts->output_image_nclx_profile_passthrough = 1;
  std::ofstream out(args[5], std::ios::binary);
  out.exceptions(std::ios::badbit | std::ios::failbit);
  if (args[2] == "movie"sv || rgb) {
    auto track = hold(heif_context_get_track(ctx, 0), heif_track_release);
    for (unsigned i = 0; i <= 65536; i++) {
      heif_image* img = nullptr;
      auto err = heif_track_decode_next_image(track.get(), &img,
                                              rgb ? heif_colorspace_RGB : heif_colorspace_undefined,
                                              rgb ? heif_chroma_interleaved_RGB : heif_chroma_undefined,
                                              opts.get());
      if (err.code == heif_error_End_of_sequence) return;
      check(err);
      auto pic = hold(img, heif_image_release);
      if (rgb)
        dump_rgb(img, out);
      else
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
  int n = heif_get_decoder_descriptors(vvc, d, 32);
  bool ffmpeg = false, vvdec = false, vvenc = false, uvg266 = false;
  for (int i = 0; i < n; i++) {
    const std::string_view id = heif_decoder_descriptor_get_id_name(d[i]);
    std::cout << "vvc " << id << " " << heif_decoder_descriptor_get_name(d[i]) << "\n";
    ffmpeg |= id == "ffmpeg";
    vvdec |= id == "vvdec";
  }
  const heif_encoder_descriptor* e[32];
  n = heif_get_encoder_descriptors(vvc, nullptr, e, 32);
  for (int i = 0; i < n; i++) {
    const std::string_view id = heif_encoder_descriptor_get_id_name(e[i]);
    std::cout << "vvc " << id << " " << heif_encoder_descriptor_get_name(e[i]) << "\n";
    vvenc |= id == "vvenc";
    uvg266 |= id == "uvg266";
  }
  if (!ffmpeg || !vvdec || !vvenc || !uvg266) throw std::runtime_error("missing VVC plugin");
}
}  // namespace

int main(int argc, char** argv) try {
  check(heif_init(nullptr));
#ifdef P24_PLUGINS
  Dl_info info{};
  const auto provider = std::getenv("P24_EXPECT_LIBRARY");
  if (!provider || !dladdr(reinterpret_cast<void*>(heif_context_alloc), &info) ||
      !std::filesystem::equivalent(info.dli_fname, provider))
    throw std::runtime_error("unexpected VVC provider");
  if (std::getenv("P24_MODULES")) {
    for (auto file : {"./decoder_vvdec.so", "./decoder_ffmpeg.so",
                      "./encoder_vvenc.so", "./encoder_uvg266.so"}) {
      const heif_plugin_info* plugin = nullptr;
      check(heif_load_plugin(file, &plugin));
      if (!plugin) throw std::runtime_error(file);
    }
  }
#endif
  auto ctx = hold(heif_context_alloc(), heif_context_free);
  if (argc == 1)
    describe();
  else if (argc == 3 && argv[1] == "latency"sv)
    latency(ctx.get(), argv[2]);
  else if (argc < 3 || (argv[2] != "still"sv && argv[2] != "movie"sv &&
                        !(argv[1] == "decode"sv && argv[2] == "rgb-movie"sv)))
    return 2;
  else if (argc >= 10 && argc <= 14 && argv[1] == "encode"sv)
    encode(ctx.get(), argc, argv);
  else if ((argc == 6 || argc == 7) && argv[1] == "decode"sv)
    decode(ctx.get(), argc, argv);
  else
    return 2;
  ctx.reset();
  heif_deinit();
  return 0;
} catch (const std::exception& e) {
  std::cerr << e.what() << "\n";
  return 1;
}
