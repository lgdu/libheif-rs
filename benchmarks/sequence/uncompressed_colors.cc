// SPDX-License-Identifier: LGPL-3.0-or-later
// Read the pinned upstream fixtures, strip row padding, export native bytes.
#include <libheif/heif.h>
#include <cstdio>
#include <cstdlib>
#include <fstream>
#include <string>

static void check(heif_error error) {
  if (error.code != heif_error_Ok) {
    std::fprintf(stderr, "%s\n", error.message);
    std::exit(1);
  }
}

static void convert(const std::string& name, int depth, bool white = false) {
  auto* ctx = heif_context_alloc();
  check(heif_context_read_from_file(ctx, (name + ".heif").c_str(), nullptr));
  heif_image_handle* handle = nullptr;
  check(heif_context_get_primary_image_handle(ctx, &handle));
  auto* opts = heif_decoding_options_alloc();
  auto* ext = heif_color_conversion_options_ext_alloc();
  if (white) {
    ext->alpha_composition_mode = heif_alpha_composition_mode_solid_color;
    ext->background_red = ext->background_green = ext->background_blue = 65535;
    opts->color_conversion_options_ext = ext;
  }
  auto chroma = depth == 8 ? heif_chroma_interleaved_RGB : heif_chroma_interleaved_RRGGBB_LE;
  heif_image* image = nullptr;
  check(heif_decode_image(handle, &image, heif_colorspace_RGB, chroma, opts));
  constexpr auto plane = heif_channel_interleaved;
  size_t stride = 0;
  const auto* data = heif_image_get_plane_readonly2(image, plane, &stride);
  const auto row = heif_image_get_width(image, plane) * (depth == 8 ? 3u : 6u);
  if (!data || heif_image_get_bits_per_pixel_range(image, plane) != depth || stride < row) {
    std::exit(1);
  }
  std::ofstream file(name + ".rgb" + std::to_string(depth), std::ios::binary);
  for (int y = 0; y < heif_image_get_height(image, plane); ++y) {
    file.write(reinterpret_cast<const char*>(data + y * stride), row);
  }
  file.close();
  if (!file) std::exit(1);
  heif_image_release(image);
  heif_color_conversion_options_ext_free(ext);
  heif_decoding_options_free(opts);
  heif_image_handle_release(handle);
  heif_context_free(ctx);
}

int main() {
  convert("bayer_8bit", 8);
  convert("bayer_8bit", 10);
  convert("bayer_12bit", 8);
  convert("bayer_12bit", 12);
  convert("alpha_composite_depth_mismatch/000", 8, true);
}
