// SPDX-License-Identifier: LGPL-3.0-or-later
// Reuse the upstream test generators verbatim, including their odd dimensions.
#include "uncompressed_sequence_odd_chroma.cc"
#include "uncompressed_sequence_tiles.cc"
#include "libheif/heif_components.h"
#include "libheif/heif_properties.h"
#include <algorithm>
#include <fstream>
#include <memory>
#include <string>

namespace {
template <typename T, class D>
auto owned(T* p, D d) {
  REQUIRE(p != nullptr);
  return std::unique_ptr<T, D>(p, d);
}
void checked(heif_error e) {
  INFO((e.message ? e.message : ""));
  REQUIRE(e.code == heif_error_Ok);
}

void dump(const heif_image* img, std::ostream& out, bool movie) {
  auto word = [&](uint32_t v) {
    for (int i = 0; i < 4; i++) out.put(static_cast<char>(v >> (8 * i)));
  };
  word(heif_image_get_primary_width(img));
  word(heif_image_get_primary_height(img));
  word(movie ? heif_image_get_duration(img) : 0);
  std::vector<uint32_t> ids(heif_image_get_number_of_used_components(img));
  REQUIRE(!ids.empty());
  heif_image_get_used_component_ids(img, ids.data());
  for (auto id : ids) {
    if (heif_image_get_component_type(img, id) != heif_cmpd_component_type_filter_array) continue;
    uint16_t w = 0, h = 0;
    REQUIRE(heif_image_get_bayer_pattern_size(img, id, &w, &h));
    REQUIRE((w == 2 && h == 2));
    heif_bayer_pattern_pixel pattern[4];
    checked(heif_image_get_bayer_pattern(img, id, pattern));
    const int expected[] = {4, 5, 5, 6};
    for (size_t i = 0; i < 4; ++i) {
      auto ref = pattern[i].component_id;
      REQUIRE(heif_image_get_component_type(img, ref) == expected[i]);
      REQUIRE(pattern[i].component_gain == 1.0f);
      REQUIRE(heif_image_get_component_width(img, ref) == 0);
    }
    // The three colour definitions do not own sample planes.
    REQUIRE(ids.size() == 4);
    ids = {id};
    break;
  }
  word(ids.size());
  for (auto id : ids) {
    const auto w = heif_image_get_component_width(img, id);
    const auto h = heif_image_get_component_height(img, id);
    const auto bits = heif_image_get_component_bits_per_pixel(img, id);
    const auto kind = heif_image_get_component_type(img, id);
    const auto format = heif_image_get_component_datatype(img, id);
    word(kind);
    word(bits);
    word(format);
    word(w);
    word(h);
    size_t stride = 0;
    auto plane = heif_image_get_component_readonly(img, id, &stride);
    CAPTURE(id, kind, format, bits, w, h, stride);
    REQUIRE(plane);
    const size_t bytes = (bits + 7) / 8;
    REQUIRE((w > 0 && h > 0 && bits > 0 && stride >= w * bytes));
    for (uint32_t y = 0; y < h; y++)
      out.write(reinterpret_cast<const char*>(plane + y * stride), w * bytes);
  }
}

auto picture(int index, int duration) {
  heif_image* img = nullptr;
  checked(heif_image_create(16, 12, heif_colorspace_RGB, heif_chroma_444, &img));
  auto result = owned(img, heif_image_release);
  int c = 0;
  for (auto channel : {heif_channel_R, heif_channel_G, heif_channel_B}) {
    checked(heif_image_add_plane(img, channel, 16, 12, 8));
    size_t stride = 0;
    auto* plane = heif_image_get_plane2(img, channel, &stride);
    REQUIRE(plane);
    for (int y = 0; y < 12; y++)
      for (int x = 0; x < 16; x++) plane[y * stride + x] = (x + 17 * y + c * 31 + index * 53) & 255;
    ++c;
  }
  heif_image_set_duration(img, duration);
  return result;
}

void write_reference(bool movie) {
  auto ctx = owned(heif_context_alloc(), heif_context_free);
  heif_encoder* enc = nullptr;
  checked(heif_context_get_encoder_for_format(ctx.get(), heif_compression_uncompressed, &enc));
  auto encoder = owned(enc, heif_encoder_release);
  if (movie) {
    heif_context_set_number_of_sequence_repetitions(ctx.get(), 2);
    heif_track* t = nullptr;
    checked(heif_context_add_visual_sequence_track(
        ctx.get(), 16, 12, heif_track_type_image_sequence, nullptr, nullptr, &t));
    auto track = owned(t, heif_track_release);
    auto opts =
        owned(heif_sequence_encoding_options_alloc(), heif_sequence_encoding_options_release);
    opts->gop_structure = heif_sequence_gop_structure_intra_only;
    int n = 0;
    for (int dt : {100, 250, 400}) {
      auto frame = picture(n++, dt);
      checked(heif_track_encode_sequence_image(t, frame.get(), enc, opts.get()));
    }
    checked(heif_track_encode_end_of_sequence(t, enc));
  } else {
    auto frame = picture(0, 0);
    checked(heif_context_encode_image(ctx.get(), frame.get(), enc, nullptr, nullptr));
  }
  checked(heif_context_write_to_file(ctx.get(), movie ? "movie-ref" : "still-ref"));
}
}  // namespace

TEST_CASE("generate uncompressed files") {
  REQUIRE(std::string(heif_get_version()) == "1.23.7");
  auto save = [](const char* file, const std::vector<uint8_t>& bytes) {
    std::ofstream stream(file, std::ios::binary);
    stream.write(reinterpret_cast<const char*>(bytes.data()), bytes.size());
    REQUIRE(stream.good());
  };
  save("movie-odd", build_uncv_sequence_file());
  save("movie-tiles", build_tiled_uncv_sequence());
  write_reference(false);
  write_reference(true);
}
TEST_CASE("read uncompressed files") {
  std::string file;
  int movie = 0;
  std::ifstream req("request");
  REQUIRE(bool(req >> movie));
  std::getline(req >> std::ws, file);
  CAPTURE(file, movie);
  auto ctx = owned(heif_context_alloc(), heif_context_free);
  checked(heif_context_read_from_file(ctx.get(), file.c_str(), nullptr));
  std::ofstream out("decoded", std::ios::binary);
  if (movie) {
    auto t = owned(heif_context_get_track(ctx.get(), 0), heif_track_release);
    for (int i = 0;; i++) {
      REQUIRE(i < 100);
      heif_image* raw = nullptr;
      heif_error err = heif_track_decode_next_image(t.get(), &raw, heif_colorspace_undefined,
                                                    heif_chroma_undefined, nullptr);
      if (err.code == heif_error_End_of_sequence) break;
      checked(err);
      auto img = owned(raw, heif_image_release);
      dump(raw, out, true);
    }
  } else {
    heif_image_handle* handle = nullptr;
    checked(heif_context_get_primary_image_handle(ctx.get(), &handle));
    auto holder = owned(handle, heif_image_handle_release);
    heif_image* raw = nullptr;
    checked(
        heif_decode_image(handle, &raw, heif_colorspace_undefined, heif_chroma_undefined, nullptr));
    auto img = owned(raw, heif_image_release);
    dump(raw, out, false);
  }
  REQUIRE(out.good());
}
