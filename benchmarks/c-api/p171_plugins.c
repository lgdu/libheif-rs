// SPDX-License-Identifier: LGPL-3.0-or-later
#include <assert.h>
#include <libheif/heif.h>
#include <libheif/heif_plugin.h>
#include <stdio.h>
#include <stdlib.h>

static void absent(const char* file) {
  const heif_plugin_info* plugin = NULL;
  heif_error err = heif_load_plugin(file, &plugin);
  assert(!plugin && err.code == 11 && err.subcode == 6000);
  const heif_encoder_descriptor* desc = NULL;
  assert(!heif_get_encoder_descriptors(heif_compression_AV1, "p171", &desc, 1));
  heif_context* ctx = heif_context_alloc();
  heif_encoder* encoder = NULL;
  assert(ctx && !heif_context_get_encoder_for_format(ctx, heif_compression_AV1, &encoder).code);
  assert(encoder && !heif_encoder_set_lossy_quality(encoder, 75).code);
  heif_encoder_release(encoder);
  heif_context_free(ctx);
}

static void decode(const char* file) {
  heif_context* ctx = heif_context_alloc();
  heif_image_handle* handle = NULL;
  heif_image* image = NULL;
  assert(ctx && !heif_context_read_from_file(ctx, file, NULL).code);
  assert(!heif_context_get_primary_image_handle(ctx, &handle).code);
  assert(!heif_decode_image(handle, &image, heif_colorspace_RGB, heif_chroma_interleaved_RGB, NULL).code);
  assert(heif_image_get_primary_width(image) == 800 && heif_image_get_primary_height(image) == 533);
  heif_image_release(image);
  heif_image_handle_release(handle);
  heif_context_free(ctx);
}

int main(int argc, char** argv) {
  assert(argc == 5);
  assert(!heif_init(NULL).code);
  absent(argv[1]);
  decode(argv[4]);
  for (int i = 0; i < 3; ++i) {
    assert(rename(argv[2], argv[3]) == 0);
    const heif_plugin_info *first = NULL, *second = NULL;
    assert(!heif_load_plugin(argv[1], &first).code && first);
    assert(!heif_load_plugin(argv[1], &second).code && second == first);
    assert(!heif_unload_plugin(first).code);
    const heif_encoder_descriptor* desc = NULL;
    assert(heif_get_encoder_descriptors(heif_compression_AV1, "p171", &desc, 1) == 1);
    heif_context* ctx = heif_context_alloc();
    heif_encoder* encoder = NULL;
    assert(ctx && !heif_context_get_encoder(ctx, desc, &encoder).code && encoder);
    assert(!heif_encoder_set_lossy_quality(encoder, 71).code);
    assert(!heif_unload_plugin(second).code);
    assert(!heif_get_encoder_descriptors(heif_compression_AV1, "p171", &desc, 1));
    // The last session must keep both the module and its helper alive.
    assert(!heif_encoder_set_lossy_quality(encoder, 42).code);
    heif_encoder_release(encoder);
    heif_context_free(ctx);
    assert(rename(argv[3], argv[2]) == 0);
    absent(argv[1]);
    decode(argv[4]);
  }
  heif_deinit();
  puts("P17 plugin: 4 dependency failures 11/6000, 3 reloads, 3 retained sessions, 4 AVIF decodes");
  return 0;
}
