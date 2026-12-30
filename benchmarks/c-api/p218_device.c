// SPDX-License-Identifier: LGPL-3.0-or-later
// The same released C client writes and reads every RGB display profile.
// No profile bytes, metadata, or generated images are part of the reports.
#include <libheif/heif.h>
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define OK(fn) do { heif_error e_ = (fn); if (e_.code) { \
  fprintf(stderr, "line %d: %d/%d %s\n", __LINE__, e_.code, e_.subcode, e_.message); exit(1); \
} } while (0)

static void write_file(heif_context* ctx, const char* path, enum heif_compression_format fmt,
                       const void* profile, size_t size) {
  heif_image* img = NULL;
  OK(heif_image_create(64, 64, heif_colorspace_YCbCr, heif_chroma_420, &img));
  for (int c = 0; c < 3; ++c) {
    int w = c ? 32 : 64;
    OK(heif_image_add_plane(img, (enum heif_channel)c, w, w, 8));
    size_t stride = 0;
    uint8_t* p = heif_image_get_plane2(img, (enum heif_channel)c, &stride);
    assert(p && stride >= (size_t)w);
    for (int y = 0; y < w; ++y)
      for (int x = 0; x < w; ++x)
        p[y * stride + x] = (uint8_t)((x * 7 + y * 13 + c * 59) & 255);
  }
  OK(heif_image_set_raw_color_profile(img, "prof", profile, size));
  heif_encoder* encoder = NULL;
  OK(heif_context_get_encoder_for_format(ctx, fmt, &encoder));
  OK(heif_encoder_set_lossy_quality(encoder, 83));
  OK(heif_context_encode_image(ctx, img, encoder, NULL, NULL));
  heif_encoder_release(encoder);
  heif_image_release(img);
  OK(heif_context_write_to_file(ctx, path));
}

static void read_file(heif_context* ctx, const char* path, const void* profile, size_t size) {
  OK(heif_context_read_from_file(ctx, path, NULL));
  heif_image_handle* handle = NULL;
  OK(heif_context_get_primary_image_handle(ctx, &handle));
  assert(heif_image_handle_get_raw_color_profile_size(handle) == size);
  uint8_t* received = malloc(size);
  assert(received);
  OK(heif_image_handle_get_raw_color_profile(handle, received));
  assert(!memcmp(profile, received, size));
  heif_image* out = NULL;
  OK(heif_decode_image(handle, &out, heif_colorspace_RGB, heif_chroma_interleaved_RGBA, NULL));
  heif_image_handle_release(handle);
  assert(heif_image_get_primary_width(out) == 64 && heif_image_get_primary_height(out) == 64);
  assert(heif_image_get_raw_color_profile_size(out) == size);
  memset(received, 0, size);
  OK(heif_image_get_raw_color_profile(out, received));
  assert(!memcmp(profile, received, size));
  free(received);
  size_t stride = 0;
  const uint8_t* rgba = heif_image_get_plane_readonly2(out, heif_channel_interleaved, &stride);
  assert(rgba && stride >= 256);
  for (int y = 0; y < 64; ++y) assert(fwrite(rgba + y * stride, 1, 256, stdout) == 256);
  heif_image_release(out);
}

int main(int argc, char** argv) {
  assert(argc == 5);
  FILE* f = fopen(argv[3], "rb");
  assert(f && !fseek(f, 0, SEEK_END));
  long n = ftell(f);
  assert(n >= 132 && n <= 4 * 1024 * 1024 && !fseek(f, 0, SEEK_SET));
  size_t size = (size_t)n;
  void* profile = malloc(size);
  assert(profile && fread(profile, 1, size, f) == size && !fclose(f));
  OK(heif_init(NULL));
  heif_context* ctx = heif_context_alloc();
  assert(ctx);
  if (!strcmp(argv[1], "write")) {
    write_file(ctx, argv[4], !strcmp(argv[2], "heic") ? heif_compression_HEVC : heif_compression_AV1,
               profile, size);
  } else {
    assert(!strcmp(argv[1], "read"));
    read_file(ctx, argv[4], profile, size);
  }
  free(profile);
  heif_context_free(ctx);
  heif_deinit();
}
