// SPDX-License-Identifier: LGPL-3.0-or-later
// Encode a single RGB input twice with identical settings except for auto-tiles.
#include <libheif/heif.h>
#include <stdio.h>

#define CHECK(call) do {                                   \
  struct heif_error status = (call);                       \
  if (status.code) {                                       \
    fprintf(stderr, "%s: %s\n", #call, status.message);   \
    return 1;                                              \
  }                                                        \
} while (0)

int main(int argc, char** argv) {
  if (argc != 4) return 2;
  CHECK(heif_init(NULL));
  struct heif_context* src = heif_context_alloc();
  CHECK(heif_context_read_from_file(src, argv[1], NULL));
  struct heif_image_handle* input = NULL;
  CHECK(heif_context_get_primary_image_handle(src, &input));
  struct heif_image* image = NULL;
  CHECK(heif_decode_image(input, &image, heif_colorspace_RGB, heif_chroma_interleaved_RGB, NULL));
  for (int enabled = 0; enabled <= 1; ++enabled) {
    struct heif_context* dst = heif_context_alloc();
    struct heif_encoder* encoder = NULL;
    CHECK(heif_context_get_encoder_for_format(dst, heif_compression_AV1, &encoder));
    CHECK(heif_encoder_set_lossy_quality(encoder, 75));
    CHECK(heif_encoder_set_parameter_boolean(encoder, "auto-tiles", enabled));
    CHECK(heif_context_encode_image(dst, image, encoder, NULL, NULL));
    CHECK(heif_context_write_to_file(dst, argv[2 + enabled]));
    heif_encoder_release(encoder);
    heif_context_free(dst);
  }
  heif_image_release(image);
  heif_image_handle_release(input);
  heif_context_free(src);
  heif_deinit();
  return 0;
}
