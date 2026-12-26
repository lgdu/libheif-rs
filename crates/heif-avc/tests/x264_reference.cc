// SPDX-License-Identifier: LGPL-3.0-or-later
// Run one still or sequence through libheif's public x264 parameter API.
// The companion Rust test supplies tightly packed 8- or 10-bit YCbCr planes.
#include <libheif/heif.h>
#include <libheif/heif_sequences.h>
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
  auto reset = [&]() {
    if (encoder) heif_encoder_release(encoder);
    check(heif_context_get_encoder_for_format(ctx, heif_compression_AVC, &encoder));
    check(heif_encoder_set_parameter(encoder, "x264:threads", "1"));
  };
  reset();
  bool sequence = false, preferred = false;
  heif_chroma source = heif_chroma_444;
  int depth = 8;
  for (int i = 2; i < argc; i += 2) {
    const char* name = argv[i];
    const char* value = argv[i + 1];
    if (!std::strcmp(name, "@quality"))
      check(heif_encoder_set_lossy_quality(encoder, std::atoi(value)));
    else if (!std::strcmp(name, "@lossless"))
      check(heif_encoder_set_lossless(encoder, std::atoi(value)));
    else if (!std::strcmp(name, "@reset"))
      reset();
    else if (!std::strcmp(name, "@sequence"))
      sequence = true;
    else if (!std::strcmp(name, "@preferred"))
      preferred = true;
    else if (!std::strcmp(name, "@source")) {
      source = std::atoi(value) == 420 ? heif_chroma_420 : heif_chroma_422;
      depth = std::strstr(value, "p10") ? 10 : 8;
    }
    else
      check(heif_encoder_set_parameter(encoder, name, value));
  }
  for (auto p = heif_encoder_list_parameters(encoder); *p; ++p) {
    const char* name = heif_encoder_parameter_get_name(*p);
    char value[64];
    check(heif_encoder_get_parameter(encoder, name, value, sizeof(value)));
    std::printf("%s %d %s\n", name, heif_encoder_has_default(encoder, name), value);
  }
  heif_image* img = nullptr;
  check(heif_image_create(96, 64, heif_colorspace_YCbCr, source, &img));
  auto nclx = heif_nclx_color_profile_alloc();
  nclx->color_primaries = static_cast<heif_color_primaries>(1);
  nclx->transfer_characteristics = static_cast<heif_transfer_characteristics>(13);
  nclx->matrix_coefficients = static_cast<heif_matrix_coefficients>(6);
  nclx->full_range_flag = 1;
  check(heif_image_set_nclx_color_profile(img, nclx));
  heif_nclx_color_profile_free(nclx);
  for (auto c : {heif_channel_Y, heif_channel_Cb, heif_channel_Cr}) {
    const int w = c == heif_channel_Y || source == heif_chroma_444 ? 96 : 48;
    const int h = c == heif_channel_Y || source != heif_chroma_420 ? 64 : 32;
    check(heif_image_add_plane(img, c, w, h, depth));
    size_t stride = 0;
    auto plane = heif_image_get_plane2(img, c, &stride);
    const size_t bytes = w * (depth == 8 ? 1 : 2);
    for (int y = 0; y < h; ++y)
      if (std::fread(plane + stride * y, 1, bytes, stdin) != bytes) return 1;
  }
  int result = 0;
  if (sequence) {
    auto opts = heif_sequence_encoding_options_alloc();
    opts->color_conversion_options.only_use_preferred_chroma_algorithm = preferred;
    opts->keyframe_distance_max = 250;
    opts->gop_structure = heif_sequence_gop_structure_lowdelay;
    auto track_opts = heif_track_options_alloc();
    heif_track_options_set_timescale(track_opts, 1000);
    heif_context_set_number_of_sequence_repetitions(ctx, 1);
    heif_track* track = nullptr;
    check(heif_context_add_visual_sequence_track(ctx, 96, 64, heif_track_type_image_sequence,
                                                track_opts, opts, &track));
    heif_image_set_duration(img, 40);
    for (int i = 0; i < 3; ++i)
      check(heif_track_encode_sequence_image(track, img, encoder, opts));
    check(heif_track_encode_end_of_sequence(track, encoder));
    heif_track_release(track);
    heif_track_options_release(track_opts);
    heif_sequence_encoding_options_release(opts);
  } else {
    auto opts = heif_encoding_options_alloc();
    opts->color_conversion_options.only_use_preferred_chroma_algorithm = preferred;
    auto status = heif_context_encode_image(ctx, img, encoder, preferred ? opts : nullptr, nullptr);
    heif_encoding_options_free(opts);
    if (status.code == heif_error_Usage_error &&
        status.subcode == heif_suberror_Unsupported_parameter)
      result = 2;
    else if (status.code == heif_error_Usage_error &&
             status.subcode == heif_suberror_Invalid_parameter_value)
      result = 3;
    else if (status.code == heif_error_Encoder_plugin_error &&
             status.subcode == heif_suberror_Invalid_image_size)
      result = 4;
    else
      check(status);
  }
  if (!result) check(heif_context_write_to_file(ctx, argv[1]));
  heif_image_release(img);
  heif_encoder_release(encoder);
  heif_context_free(ctx);
  heif_deinit();
  return result;
}
