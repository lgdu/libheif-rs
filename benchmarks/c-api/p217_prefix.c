// SPDX-License-Identifier: LGPL-3.0-or-later
// Simulate separately compiled v1..4 readers. Supply only fields present in
// that version and release the short allocation before accessing any pixels.
#include <libheif/heif.h>
#include <libheif/heif_tiling.h>
#include <assert.h>
#include <inttypes.h>
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef struct {
  uint8_t version;
  uint8_t ignore_transformations;
  void (*start)(heif_progress_step, int, void *);
  void (*progress)(heif_progress_step, int, void *);
  void (*end)(heif_progress_step, void *);
  void *user;
} v1;
typedef struct {
  v1 base;
  uint8_t to8;
  uint8_t strict;
  const char *decoder;
} v4;
_Static_assert(sizeof(v1) == offsetof(heif_decoding_options, convert_hdr_to_8bit), "v1 ABI");
_Static_assert(offsetof(v4, strict) == offsetof(heif_decoding_options, strict_decoding), "v3 ABI");
_Static_assert(offsetof(v4, decoder) == offsetof(heif_decoding_options, decoder_id), "v4 ABI");

static heif_error read_image(heif_image_handle *h, int version, const char *id,
                             int ignore, int tile, heif_image **out) {
  const size_t extent[] = {0, sizeof(v1), offsetof(v4, strict), offsetof(v4, strict) + 1, sizeof(v4)};
  v4 fields = {0};
  fields.base.version = (uint8_t)version;
  fields.base.ignore_transformations = (uint8_t)ignore;
  fields.to8 = 1;
  fields.strict = 1;
  fields.decoder = id;
  void *short_opts = malloc(extent[version]);
  assert(short_opts);
  memcpy(short_opts, &fields, extent[version]);
  heif_error result = tile
      ? heif_image_handle_decode_image_tile(h, out, heif_colorspace_RGB, heif_chroma_interleaved_RGBA,
                                             short_opts, 17, 18)
      : heif_decode_image(h, out, heif_colorspace_RGB, heif_chroma_interleaved_RGBA, short_opts);
  assert(!memcmp(short_opts, &fields, extent[version]));
  free(short_opts);
  return result;
}

static uint64_t visible(const heif_image *image) {
  int w = heif_image_get_primary_width(image), h = heif_image_get_primary_height(image);
  size_t stride = 0;
  const uint8_t *p = heif_image_get_plane_readonly2(image, heif_channel_interleaved, &stride);
  assert(p && w > 0 && h > 0 && stride >= 4 * (size_t)w);
  uint64_t sum = UINT64_C(14695981039346656037);
  for (int y = 0; y < h; ++y)
    for (int x = 0; x < 4 * w; ++x)
      sum = (sum ^ p[y * stride + x]) * UINT64_C(1099511628211);
  return sum;
}

int main(int argc, char **argv) {
  assert(argc == 3);
  assert(!heif_init(NULL).code);
  heif_context *ctx = heif_context_alloc();
  assert(ctx && !heif_context_read_from_file(ctx, argv[2], NULL).code);
  heif_image_handle *h = NULL;
  assert(!heif_context_get_primary_image_handle(ctx, &h).code && h);
  heif_context_free(ctx);
  uint64_t expected[2] = {0};
  for (int ignore = 0; ignore <= 1; ++ignore) {
    for (int version = 1; version <= 4; ++version) {
      heif_image *image = NULL;
      heif_error result = read_image(h, version, argv[1], ignore, 0, &image);
      assert(!result.code && image);
      uint64_t hash = visible(image);
      if (version == 1) expected[ignore] = hash;
      assert(hash == expected[ignore]);
      printf("v%d,%d,%dx%d,%016" PRIx64 "\n", version, ignore,
             heif_image_get_primary_width(image), heif_image_get_primary_height(image), hash);
      heif_image_release(image);
    }
  }
  heif_image *last = NULL;
  heif_error missing = read_image(h, 4, "p217-absent", 0, 0, &last);
  printf("absent,%d,%d,%d\n", missing.code, missing.subcode, last != NULL);
  assert(!missing.code && last && visible(last) == expected[0]);
  heif_image_release(last);
  for (int version = 1; version <= 4; ++version) {
    last = NULL;
    heif_error bad = read_image(h, version, NULL, 0, 1, &last);
    printf("tile%d,%d,%d,%d\n", version, bad.code, bad.subcode, last != NULL);
    assert(bad.code == heif_error_Usage_error && !bad.subcode && !last);
  }
  last = NULL;
  assert(!read_image(h, 1, NULL, 0, 0, &last).code && last);
  heif_image_handle_release(h);
  assert(visible(last) == expected[0]);
  heif_image_release(last);
  heif_deinit();
  return 0;
}
