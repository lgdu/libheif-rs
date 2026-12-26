// SPDX-License-Identifier: LGPL-3.0-or-later
// Read and write HEIF items and sequences through the original libheif API.
// "raw" holds packed planar frames (Y, optional Cb/Cr, optional Alpha).
// The readback stream prefixes each frame with six little-endian uint32s:
// width, height, chroma, depth, duration and alpha depth (zero if absent).
#include <libheif/heif.h>
#include <libheif/heif_sequences.h>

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
constexpr std::array channels = {heif_channel_Y, heif_channel_Cb, heif_channel_Cr, heif_channel_Alpha};
constexpr std::array encoders = {"rav1e", "svt", "kvazaar"};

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

const heif_encoder_descriptor* descriptor(const char* plugin) {
  if (std::find(encoders.begin(), encoders.end(), std::string_view(plugin)) == encoders.end())
    throw std::runtime_error("unknown encoder");
  const auto format = plugin == "kvazaar"sv ? heif_compression_HEVC : heif_compression_AV1;
  const heif_encoder_descriptor* desc = nullptr;
  if (heif_get_encoder_descriptors(format, plugin, &desc, 1) != 1 ||
      std::string_view(plugin) != heif_encoder_descriptor_get_id_name(desc))
    throw std::runtime_error("requested encoder unavailable");
  return desc;
}

auto encoder_for(heif_context* ctx, const char* plugin) {
  heif_encoder* e = nullptr;
  check(heif_context_get_encoder(ctx, descriptor(plugin), &e));
  return hold(e, heif_encoder_release);
}

void parameters(heif_context* ctx) {
  for (auto id : encoders) {
    auto encoder = encoder_for(ctx, id);
    auto* e = encoder.get();
    for (auto params = heif_encoder_list_parameters(e); params && *params; ++params) {
      const auto* p = *params;
      const char* name = heif_encoder_parameter_get_name(p);
      const char* type = "boolean";
      std::string lower, upper;
      std::ostringstream values;
      char initial[256] = {};
      if (heif_encoder_has_default(e, name))
        check(heif_encoder_get_parameter(e, name, initial, sizeof initial));
      if (heif_encoder_parameter_get_type(p) == heif_encoder_parameter_type_integer) {
        type = "integer";
        int has_min = 0, has_max = 0, min = 0, max = 0, count = 0;
        const int* choices = nullptr;
        check(heif_encoder_parameter_get_valid_integer_values(p, &has_min, &has_max, &min, &max,
                                                               &count, &choices));
        if (has_min) lower = std::to_string(min);
        if (has_max) upper = std::to_string(max);
        for (int i = 0; i < count; i++) values << (i ? " " : "") << choices[i];
      } else if (heif_encoder_parameter_get_type(p) == heif_encoder_parameter_type_string) {
        type = "string";
        const char* const* choices = nullptr;
        check(heif_encoder_parameter_get_valid_string_values(p, &choices));
        for (int i = 0; choices && choices[i]; i++) values << (i ? " " : "") << choices[i];
      }
      std::cout << id << '\t' << name << '\t' << type << '\t' << initial << '\t'
                << lower << '\t' << upper << '\t' << values.str() << '\n';
    }
  }
}

auto load(std::ifstream& in, int w, int h, int chroma, int depth, int alpha) {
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
    const bool color = c == heif_channel_Cb || c == heif_channel_Cr;
    if ((color && !chroma) || (c == heif_channel_Alpha && !alpha)) continue;
    const int width = color && chroma != 3 ? (w + 1) / 2 : w;
    const int height = color && chroma == 1 ? (h + 1) / 2 : h;
    const int bits = c == heif_channel_Alpha ? alpha : depth;
    check(heif_image_add_plane(img, c, width, height, bits));
    size_t stride = 0;
    auto* plane = heif_image_get_plane2(img, c, &stride);
    if (!plane) throw std::runtime_error("missing input plane");
    for (int y = 0; y < height; y++)
      in.read(reinterpret_cast<char*>(plane + y * stride), width * (bits == 8 ? 1 : 2));
    if (!in) throw std::runtime_error("short input");
  }
  return image;
}

void encode(heif_context* ctx, int argc, char** args) {
  const bool movie = args[2] == "movie"sv;
  const std::string_view plugin = args[3], quality = args[8];
  const int width = number(args[4], 1, 8192), height = number(args[5], 1, 8192);
  const int chroma = number(args[6], 0, 3), depth = number(args[7], 8, 12);
  const int alpha = argc > 14 ? number(args[14], 0, 12) : 0;
  const int speed = argc > 15 ? number(args[15], -1, 13) : -1;
  const int threads = argc > 16 ? number(args[16], 0, 16) : 0;
  if (depth % 2 || (alpha && (alpha < 8 || alpha % 2)))
    throw std::runtime_error("invalid bit depth");
  std::ifstream in("raw", std::ios::binary);
  auto encoder = encoder_for(ctx, args[3]);
  auto* e = encoder.get();
  if (quality == "lossless") {
    check(heif_encoder_set_lossless(e, 1));
  } else if (quality != "default") {
    check(heif_encoder_set_lossy_quality(e, number(quality, 0, 100)));
  }
  if (plugin == "rav1e" && chroma > 1)
    check(heif_encoder_set_parameter_string(e, "chroma", chroma == 2 ? "422" : "444"));
  if (speed >= 0) check(heif_encoder_set_parameter_integer(e, "speed", speed));
  if (threads > 0) check(heif_encoder_set_parameter_integer(e, "threads", threads));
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
    heif_context_set_number_of_sequence_repetitions(ctx, argc > 11 ? number(args[11], 1, 64) : 2);
    heif_track* t = nullptr;
    check(heif_context_add_visual_sequence_track(ctx, width, height, heif_track_type_image_sequence,
                                                 track_opts.get(), opts.get(), &t));
    auto track = hold(t, heif_track_release);
    std::istringstream durations(argc > 10 ? args[10] : "100,250,400");
    std::string duration;
    unsigned count = 0;
    while (std::getline(durations, duration, ',')) {
      if (++count > 1024) throw std::runtime_error("too many durations");
      auto image = load(in, width, height, chroma, depth, alpha);
      heif_image_set_duration(image.get(), number(duration, 1, 1000000));
      check(heif_track_encode_sequence_image(t, image.get(), e, opts.get()));
    }
    if (!count) throw std::runtime_error("no durations");
    check(heif_track_encode_end_of_sequence(t, e));
  } else {
    auto image = load(in, width, height, chroma, depth, alpha);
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
  const int depth = heif_image_get_bits_per_pixel_range(image, heif_channel_Y);
  const int alpha = heif_image_has_channel(image, heif_channel_Alpha)
                        ? heif_image_get_bits_per_pixel_range(image, heif_channel_Alpha) : 0;
  word(heif_image_get_primary_width(image));
  word(heif_image_get_primary_height(image));
  word(cs == heif_colorspace_monochrome ? 0 : heif_image_get_chroma_format(image));
  word(depth);
  word(movie ? heif_image_get_duration(image) : 0);
  word(alpha);
  for (auto c : channels) {
    if (c == heif_channel_Alpha && !alpha) continue;
    if (cs == heif_colorspace_monochrome && (c == heif_channel_Cb || c == heif_channel_Cr)) continue;
    auto width = heif_image_get_width(image, c), height = heif_image_get_height(image, c);
    size_t stride = 0;
    const auto* data = heif_image_get_plane_readonly2(image, c, &stride);
    const int bits = c == heif_channel_Alpha ? alpha : depth;
    if (!data || heif_image_get_bits_per_pixel_range(image, c) != bits)
      throw std::runtime_error("output components");
    for (int y = 0; y < height; y++)
      out.write(reinterpret_cast<const char*>(data + y * stride), width * (bits > 8 ? 2 : 1));
  }
}

void decode(heif_context* ctx, int argc, char** args) {
  const heif_decoder_descriptor* decoders[32];
  auto codec = args[3] == "libde265"sv ? heif_compression_HEVC : heif_compression_AV1;
  int count = heif_get_decoder_descriptors(codec, decoders, 32);
  bool available = false;
  for (int i = 0; i < count; i++)
    available |= std::string_view(args[3]) == heif_decoder_descriptor_get_id_name(decoders[i]);
  if (!available) throw std::runtime_error("requested decoder unavailable");
  check(heif_context_read_from_file(ctx, args[4], nullptr));
  auto opts = hold(heif_decoding_options_alloc(), heif_decoding_options_free);
  opts->decoder_id = args[3];
  opts->num_codec_threads = argc > 6 ? number(args[6], 1, 64) : 1;
  opts->output_image_nclx_profile_passthrough = 1;
  std::ofstream out(args[5], std::ios::binary);
  out.exceptions(std::ios::badbit | std::ios::failbit);
  if (args[2] == "movie"sv) {
    auto track = hold(heif_context_get_track(ctx, 0), heif_track_release);
    for (unsigned i = 0; i <= 65536; i++) {
      heif_image* img = nullptr;
      auto err = heif_track_decode_next_image(track.get(), &img, heif_colorspace_undefined,
                                              heif_chroma_undefined, opts.get());
      if (err.code == heif_error_End_of_sequence) {
        out.close();
        return;
      }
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
  out.close();
}

void describe() {
  std::cout << "libheif " << heif_get_version() << "\n";
  for (auto id : encoders) {
    const auto* d = descriptor(id);
    std::cout << "encoder " << id << " " << heif_encoder_descriptor_get_name(d)
              << " lossless=" << heif_encoder_descriptor_supports_lossless_compression(d) << "\n";
  }
  for (auto codec : {heif_compression_HEVC, heif_compression_AV1}) {
    const heif_decoder_descriptor* d[32];
    int n = heif_get_decoder_descriptors(codec, d, 32);
    for (int i = 0; i < n; i++)
      std::cout << "decoder " << heif_decoder_descriptor_get_id_name(d[i])
                << " " << heif_decoder_descriptor_get_name(d[i]) << "\n";
  }
}
}  // namespace

int main(int argc, char** argv) try {
  check(heif_init(nullptr));
  auto ctx = hold(heif_context_alloc(), heif_context_free);
  if (argc == 1)
    describe();
  else if (argc == 2 && argv[1] == "params"sv)
    parameters(ctx.get());
  else if (argc < 3 || (argv[2] != "still"sv && argv[2] != "movie"sv))
    return 2;
  else if (argc >= 10 && argc <= 17 && argv[1] == "encode"sv)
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
