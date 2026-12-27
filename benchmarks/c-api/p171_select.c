// SPDX-License-Identifier: LGPL-3.0-or-later
// Usage: ./select-decoder [libde265 example.heic | dav1d example.avif]
#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <libheif/heif.h>

int main(int argc, char** argv) {
  if (argc != 1 && argc != 3) return 2;
  if (heif_init(NULL).code) return 1;
  int status = 1;
  heif_context* ctx = NULL;
  heif_image_handle* handle = NULL;
  heif_decoding_options* opts = NULL;
  heif_image* image = NULL;
  const heif_decoder_descriptor* providers[64];
  int found = 0;
  int n = heif_get_decoder_descriptors(heif_compression_undefined, providers, 64);
  for (int i = 0; i < n && i < 64; ++i) {
    const char* id = heif_decoder_descriptor_get_id_name(providers[i]);
    if (!id) continue;
    if (argc == 1) puts(id);
    else if (strcmp(id, argv[1]) == 0) found = 1;
  }
  if (argc == 1) { status = n > 0 ? 0 : 1; goto done; }
  if (!found) {
    fprintf(stderr, "Decoder '%s' is unavailable\n", argv[1]);
    status = 2;
    goto done;
  }
  ctx = heif_context_alloc();
  opts = heif_decoding_options_alloc();
  if (!ctx || !opts) goto done;
  opts->decoder_id = argv[1];
  heif_error err = heif_context_read_from_file(ctx, argv[2], NULL);
  if (!err.code) err = heif_context_get_primary_image_handle(ctx, &handle);
  if (!err.code) err = heif_decode_image(handle, &image, heif_colorspace_RGB, heif_chroma_interleaved_RGBA, opts);
  if (err.code) {
    fprintf(stderr, "Decode failed (%d/%d) %s\n", err.code, err.subcode, err.message);
    goto done;
  }
  int stride = 0;
  const uint8_t* p = heif_image_get_plane_readonly(image, heif_channel_interleaved, &stride);
  int w = heif_image_get_primary_width(image), h = heif_image_get_primary_height(image);
  if (!p || w <= 0 || h <= 0 || w > stride / 4) goto done;
  uint64_t hash = UINT64_C(14695981039346656037);
  for (int y = 0; y < h; ++y)
    for (int x = 0; x < 4*w; ++x)
      hash = (hash ^ p[(size_t)y * stride + x]) * UINT64_C(1099511628211);
  printf("%s %dx%d %016" PRIx64 "\n", argv[1], w, h, hash);
  status = 0;
done:
  if (image) heif_image_release(image);
  if (handle) heif_image_handle_release(handle);
  if (opts) heif_decoding_options_free(opts);
  if (ctx) heif_context_free(ctx);
  heif_deinit();
  return status;
}
