// SPDX-License-Identifier: LGPL-3.0-or-later
// Decode to the same PPM layout as the Rust example. No benchmark input filter.
#include <libheif/heif.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static void check(struct heif_error result) {
  if (result.code != heif_error_Ok) {
    fprintf(stderr, "reference decode failed: %s\n", result.message);
    exit(1);
  }
}

int main(int argc, char **argv) {
  if (argc != 3 || strcmp(heif_get_version(), argv[2]) != 0) return 2;
  check(heif_init(NULL));
  struct heif_context *ctx = heif_context_alloc();
  if (!ctx) return 1;
  check(heif_context_read_from_file(ctx, argv[1], NULL));
  struct heif_image_handle *handle = NULL;
  check(heif_context_get_primary_image_handle(ctx, &handle));
  struct heif_image *image = NULL;
  check(heif_decode_image(handle, &image, heif_colorspace_RGB,
                          heif_chroma_interleaved_RGB, NULL));
  const int w = heif_image_get_primary_width(image);
  const int h = heif_image_get_primary_height(image);
  size_t stride;
  const uint8_t *plane = heif_image_get_plane_readonly2(image, heif_channel_interleaved, &stride);
  if (!plane || w != 128 || h != 96 || stride < (size_t)w * 3) return 1;
  printf("P6\n%d %d\n255\n", w, h);
  for (int y = 0; y < h; ++y) {
    if (fwrite(plane + stride * y, 3, w, stdout) != (size_t)w) return 1;
  }
  heif_image_release(image);
  heif_image_handle_release(handle);
  heif_context_free(ctx);
  heif_deinit();
  return 0;
}
