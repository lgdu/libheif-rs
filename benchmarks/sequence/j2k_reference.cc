// SPDX-License-Identifier: LGPL-3.0-or-later
// A separate libheif process for each encode or decode request.
#include <libheif/heif.h>
#include <libheif/heif_sequences.h>
#include <array>
#include <fstream>
#include <iostream>
#include <memory>
#include <stdexcept>
#include <string>

namespace {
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
constexpr std::array channels = {heif_channel_Y, heif_channel_Cb, heif_channel_Cr};
void encode(heif_context* ctx, int argc, char** args) {
  const bool single = std::string(args[2]) == "single";
  const bool movie = single || std::string(args[2]) == "movie";
  const std::string codec = args[3];
  const bool ht = codec == "ht" || codec.rfind("ht-", 0) == 0;
  const int width = std::stoi(args[4]), height = std::stoi(args[5]), id = std::stoi(args[6]),
            depth = std::stoi(args[7]);
  const std::string mode = args[8];
  const bool lossless = mode == "lossless";
  std::ifstream in("raw", std::ios::binary);
  heif_encoder* e = nullptr;
  check(heif_context_get_encoder_for_format(
      ctx, ht ? heif_compression_HTJ2K : heif_compression_JPEG2000, &e));
  auto encoder = hold(e, heif_encoder_release);
  if (mode != "default" && mode != "parameters") {
    check(heif_encoder_set_lossless(e, lossless));
    if (!ht && !lossless) check(heif_encoder_set_lossy_quality(e, 70));
  }
  if (codec.rfind("ht-", 0) == 0)
    check(heif_encoder_set_parameter_integer(e, "num_decompositions", std::stoi(codec.substr(3))));
  if (id && mode != "parameters")
    check(heif_encoder_set_parameter_string(e, "chroma",
                                            id == 1   ? "420"
                                            : id == 2 ? "422"
                                                      : "444"));
  // Parameter probes can start from the actual plugin defaults. Keep the
  // dedicated setters distinct from named parameters in the generic API.
  bool preferred = false;
  int matrix = 6, full_range = 1;
  for (int i = 10; i < argc; i += 2) {
    const std::string key = args[i];
    if (key == "--preferred-chroma")
      preferred = std::stoi(args[i + 1]) != 0;
    else if (key == "--matrix")
      matrix = std::stoi(args[i + 1]);
    else if (key == "--full-range")
      full_range = std::stoi(args[i + 1]);
    else if (key == "--quality")
      check(heif_encoder_set_lossy_quality(e, std::stoi(args[i + 1])));
    else if (key == "--lossless")
      check(heif_encoder_set_lossless(e, std::stoi(args[i + 1])));
    else
      check(heif_encoder_set_parameter(e, args[i], args[i + 1]));
  }
  auto opts = hold(heif_sequence_encoding_options_alloc(), heif_sequence_encoding_options_release);
  opts->gop_structure = heif_sequence_gop_structure_intra_only;
  heif_track* t = nullptr;
  if (movie) {
    heif_context_set_number_of_sequence_repetitions(ctx, single ? 1 : 2);
    check(heif_context_add_visual_sequence_track(ctx, width, height, heif_track_type_image_sequence,
                                                 nullptr, nullptr, &t));
  }
  std::unique_ptr<heif_track, decltype(&heif_track_release)> track(t, heif_track_release);
  for (int duration : {100, 250, 400}) {
    heif_image* pic = nullptr;
    check(heif_image_create(width, height, id ? heif_colorspace_YCbCr : heif_colorspace_monochrome,
                            id ? static_cast<heif_chroma>(id) : heif_chroma_monochrome, &pic));
    auto image = hold(pic, heif_image_release);
    auto profile = hold(heif_nclx_color_profile_alloc(), heif_nclx_color_profile_free);
    profile->color_primaries = static_cast<heif_color_primaries>(1);
    profile->transfer_characteristics = static_cast<heif_transfer_characteristics>(13);
    profile->matrix_coefficients = static_cast<heif_matrix_coefficients>(matrix);
    profile->full_range_flag = full_range;
    check(heif_image_set_nclx_color_profile(pic, profile.get()));
    for (auto c : channels) {
      if (!id && c != heif_channel_Y) break;
      int w = c == heif_channel_Y || id == 3 ? width : (width + 1) / 2;
      int h = c == heif_channel_Y || id != 1 ? height : (height + 1) / 2;
      check(heif_image_add_plane(pic, c, w, h, depth));
      size_t stride = 0;
      auto* data = heif_image_get_plane2(pic, c, &stride);
      for (int y = 0; y < h; y++)
        in.read(reinterpret_cast<char*>(data + y * stride), w * (depth > 8 ? 2 : 1));
      if (!in) throw std::runtime_error("short source");
    }
    if (!movie) {
      if (preferred) {
        auto settings = hold(heif_encoding_options_alloc(), heif_encoding_options_free);
        settings->color_conversion_options.only_use_preferred_chroma_algorithm = true;
        check(heif_context_encode_image(ctx, pic, e, settings.get(), nullptr));
      } else {
        check(heif_context_encode_image(ctx, pic, e, nullptr, nullptr));
      }
      break;
    }
    heif_image_set_duration(pic, duration);
    check(heif_track_encode_sequence_image(t, pic, e, opts.get()));
    if (single) break;
  }
  if (movie) check(heif_track_encode_end_of_sequence(t, e));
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
  const bool movie = std::string(args[2]) != "still";
  check(heif_context_read_from_file(ctx, args[4], nullptr));
  auto opts = hold(heif_decoding_options_alloc(), heif_decoding_options_free);
  opts->decoder_id = args[3];
  opts->num_codec_threads = 1;
  opts->output_image_nclx_profile_passthrough = 1;
  std::ofstream out(args[5], std::ios::binary);
  if (movie) {
    auto track = hold(heif_context_get_track(ctx, 0), heif_track_release);
    for (int i = 0; i <= 6; i++) {
      heif_image* img = nullptr;
      auto err = heif_track_decode_next_image(track.get(), &img, heif_colorspace_undefined,
                                              heif_chroma_undefined, opts.get());
      if (err.code == heif_error_End_of_sequence) return;
      check(err);
      auto pic = hold(img, heif_image_release);
      dump(img, true, out);
    }
    throw std::runtime_error("too many frames");
  }
  heif_image_handle* h = nullptr;
  check(heif_context_get_primary_image_handle(ctx, &h));
  auto handle = hold(h, heif_image_handle_release);
  heif_image* img = nullptr;
  check(heif_decode_image(h, &img, heif_colorspace_undefined, heif_chroma_undefined, opts.get()));
  auto pic = hold(img, heif_image_release);
  dump(img, false, out);
}
}  // namespace

int main(int argc, char** argv) try {
  check(heif_init(nullptr));
  auto ctx = hold(heif_context_alloc(), heif_context_free);
  if (argc >= 10 && argc % 2 == 0 && std::string(argv[1]) == "encode")
    encode(ctx.get(), argc, argv);
  else if (argc == 6 && std::string(argv[1]) == "decode")
    decode(ctx.get(), argv);
  else if (argc == 1) {
    for (auto codec : {heif_compression_JPEG2000, heif_compression_HTJ2K}) {
      const heif_decoder_descriptor* d[32];
      int n = heif_get_decoder_descriptors(codec, d, 32);
      for (int i = 0; i < n; i++)
        std::cout << (codec == heif_compression_HTJ2K ? "ht" : "j2k") << " "
                  << heif_decoder_descriptor_get_id_name(d[i]) << "\n";
    }
  } else
    return 2;
  ctx.reset();
  heif_deinit();
  return 0;
} catch (const std::exception& e) {
  std::cerr << e.what() << "\n";
  return 1;
}
