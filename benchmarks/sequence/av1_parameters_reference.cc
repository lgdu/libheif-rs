// SPDX-License-Identifier: LGPL-3.0-or-later
// Used by heif-avif/tests/parameters.rs. Emit one independently encoded AVIF
// on stdout. The synthetic YCbCr source is regenerated on both sides.
#include <libheif/heif.h>

#include <cstdio>
#include <cstring>
#include <memory>
#include <stdexcept>
#include <string>

namespace {
void check(heif_error e) {
  if (e.code != heif_error_Ok) throw std::runtime_error(e.message);
}

template<class T, class Release>
auto hold(T* p, Release release) {
  if (!p) throw std::runtime_error("allocation failed");
  return std::unique_ptr<T, decltype(release)>(p, release);
}

auto pattern() {
  heif_image* ptr = nullptr;
  check(heif_image_create(256, 128, heif_colorspace_YCbCr, heif_chroma_420, &ptr));
  auto image = hold(ptr, heif_image_release);
  auto color = hold(heif_nclx_color_profile_alloc(), heif_nclx_color_profile_free);
  color->color_primaries = static_cast<heif_color_primaries>(1);
  color->transfer_characteristics = static_cast<heif_transfer_characteristics>(13);
  color->matrix_coefficients = static_cast<heif_matrix_coefficients>(6);
  color->full_range_flag = 1;
  check(heif_image_set_nclx_color_profile(ptr, color.get()));
  unsigned k = 0;
  for (auto channel : {heif_channel_Y, heif_channel_Cb, heif_channel_Cr}) {
    const int width = channel == heif_channel_Y ? 256 : 128;
    const int height = width / 2;
    check(heif_image_add_plane(ptr, channel, width, height, 8));
    size_t stride = 0;
    auto* plane = heif_image_get_plane2(ptr, channel, &stride);
    if (!plane || stride < size_t(width)) throw std::runtime_error("invalid plane");
    for (int y = 0; y < height; ++y)
      for (int x = 0; x < width; ++x, ++k)
        plane[y * stride + x] = (k * 37 + (k >> 8) * 61 + (k % 73) * 9) & 255;
  }
  return image;
}

heif_error output(heif_context*, const void* data, size_t len, void*) {
  if (std::fwrite(data, 1, len, stdout) != len)
    return {heif_error_Encoding_error, heif_suberror_Unspecified, "short write"};
  return {heif_error_Ok, heif_suberror_Unspecified, "success"};
}
}  // namespace

int main(int argc, char** argv) try {
  if (argc < 2 || argc % 2 != 0 || std::strcmp(heif_get_version(), "1.23.7") != 0)
    throw std::runtime_error("expected libheif 1.23.7, plugin id and name/value pairs");
  auto context = hold(heif_context_alloc(), heif_context_free);
  const heif_encoder_descriptor* d = nullptr;
  if (heif_get_encoder_descriptors(heif_compression_AV1, argv[1], &d, 1) != 1 ||
      std::strcmp(heif_encoder_descriptor_get_id_name(d), argv[1]) != 0)
    throw std::runtime_error("requested plugin unavailable");
  heif_encoder* ptr = nullptr;
  check(heif_context_get_encoder(context.get(), d, &ptr));
  auto encoder = hold(ptr, heif_encoder_release);
  auto options = hold(heif_encoding_options_alloc(), heif_encoding_options_free);
  for (int i = 2; i < argc; i += 2) {
    if (!std::strcmp(argv[i], "@strict"))
      options->color_conversion_options.only_use_preferred_chroma_algorithm = true;
    else if (!std::strcmp(argv[i], "@quality"))
      check(heif_encoder_set_lossy_quality(ptr, std::stoi(argv[i+1])));
    else if (!std::strcmp(argv[i], "@lossless"))
      check(heif_encoder_set_lossless(ptr, std::stoi(argv[i+1])));
    else
      check(heif_encoder_set_parameter(ptr, argv[i], argv[i+1]));
  }
  auto image = pattern();
  check(heif_context_encode_image(context.get(), image.get(), ptr, options.get(), nullptr));
  heif_writer writer{1, output};
  check(heif_context_write(context.get(), &writer, nullptr));
  return 0;
} catch (const std::exception& error) {
  std::fprintf(stderr, "%s\n", error.what());
  return 1;
}
