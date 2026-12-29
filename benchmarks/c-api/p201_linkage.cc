// SPDX-License-Identifier: LGPL-3.0-or-later
// Exercise the installed upstream C++ wrapper and its sole public data symbol.
#include <libheif/heif_cxx.h>
#include <cinttypes>
#include <cstdio>

#if defined(EXPECT_STATIC) && !defined(LIBHEIF_STATIC_BUILD)
#error The static CMake target must propagate LIBHEIF_STATIC_BUILD
#endif

static int decode(const char* id, const char* file) {
  heif::Context ctx;
  ctx.read_from_file(file);
  const auto pixels = ctx.get_primary_image_handle().decode_image(
      heif_colorspace_RGB, heif_chroma_interleaved_RGBA);
  const auto channel = heif_channel_interleaved;
  int stride = 0;
  const auto* data = pixels.get_plane(channel, &stride);
  const int width = pixels.get_width(channel);
  const int height = pixels.get_height(channel);
  if (!data || width <= 0 || height <= 0 || width > stride / 4) return 1;
  uint64_t hash = UINT64_C(14695981039346656037);
  for (int y = 0; y < height; ++y)
    for (int x = 0; x < width * 4; ++x)
      hash = (hash ^ data[size_t(y) * stride + x]) * UINT64_C(1099511628211);
  std::printf("%s %dx%d %016" PRIx64 "\n", id, width, height, hash);
  return 0;
}

int main(int argc, char** argv) {
  if (argc != 3 || heif_error_success.code || heif_init(nullptr).code) return 2;
  heif_color_conversion_options color{};
  heif_color_conversion_options_set_defaults(&color);
#ifdef EXPECT_SHARP
  if ((color.preferred_chroma_downsampling_algorithm == heif_chroma_downsampling_sharp_yuv)
      != bool(EXPECT_SHARP)) return 3;
#endif
  int result = decode(argv[1], argv[2]);
  heif_deinit();
  return result;
}
