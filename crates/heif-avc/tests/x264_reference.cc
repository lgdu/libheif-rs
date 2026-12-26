// SPDX-License-Identifier: LGPL-3.0-or-later
// P11.11. Run one still encoding through libheif's public parameter API.
// The companion Rust test supplies tightly packed 8-bit 4:4:4 planes.
#include <libheif/heif.h>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <initializer_list>

static void check(heif_error error) {
  if (error.code) {
    std::fprintf(stderr, "%d/%d %s\n", error.code, error.subcode, error.message);
    std::exit(1);
  }
}

int main(int argc, char** argv) {
  if (argc % 2 != 0) return 1;
  check(heif_init(nullptr));
  if (std::strcmp(heif_get_version(), "1.23.7")) return 1;
  auto ctx = heif_context_alloc();
  heif_encoder* encoder = nullptr;
  check(heif_context_get_encoder_for_format(ctx, heif_compression_AVC, &encoder));
  check(heif_encoder_set_parameter(encoder, "x264:threads", "1"));
  for (int i = 2; i < argc; i += 2)
    check(heif_encoder_set_parameter(encoder, argv[i], argv[i + 1]));
  for (auto p = heif_encoder_list_parameters(encoder); *p; ++p) {
    const char* name = heif_encoder_parameter_get_name(*p);
    char value[64];
    check(heif_encoder_get_parameter(encoder, name, value, sizeof(value)));
    std::printf("%s %d %s\n", name, heif_encoder_has_default(encoder, name), value);
  }
  heif_image* img = nullptr;
  check(heif_image_create(96, 64, heif_colorspace_YCbCr, heif_chroma_444, &img));
  auto nclx = heif_nclx_color_profile_alloc();
  nclx->color_primaries = static_cast<heif_color_primaries>(1);
  nclx->transfer_characteristics = static_cast<heif_transfer_characteristics>(13);
  nclx->matrix_coefficients = static_cast<heif_matrix_coefficients>(6);
  nclx->full_range_flag = 1;
  check(heif_image_set_nclx_color_profile(img, nclx));
  heif_nclx_color_profile_free(nclx);
  for (auto c : {heif_channel_Y, heif_channel_Cb, heif_channel_Cr}) {
    check(heif_image_add_plane(img, c, 96, 64, 8));
    size_t stride = 0;
    auto plane = heif_image_get_plane2(img, c, &stride);
    for (int y = 0; y < 64; ++y)
      if (std::fread(plane + stride * y, 1, 96, stdin) != 96) return 1;
  }
  auto status = heif_context_encode_image(ctx, img, encoder, nullptr, nullptr);
  bool unsupported = status.code == heif_error_Usage_error &&
                     status.subcode == heif_suberror_Unsupported_parameter;
  if (!unsupported) {
    check(status);
    check(heif_context_write_to_file(ctx, argv[1]));
  }
  heif_image_release(img);
  heif_encoder_release(encoder);
  heif_context_free(ctx);
  heif_deinit();
  return unsupported ? 2 : 0;
}
