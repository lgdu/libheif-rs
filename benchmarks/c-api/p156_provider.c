// SPDX-License-Identifier: LGPL-3.0-or-later
// A single installed-header client for the CMake and native package tests.
#include <libheif/heif.h>
#include <assert.h>
#include <stdio.h>
#include <string.h>
#include <stdlib.h>

static void codec(enum heif_compression_format f, int dec, int enc) {
  assert(!!heif_have_decoder_for_format(f) == dec);
  assert(!!heif_have_encoder_for_format(f) == enc);
  const heif_decoder_descriptor *dd[16];
  const heif_encoder_descriptor *ed[16];
  assert((heif_get_decoder_descriptors(f, dd, 16) > 0) == dec);
  assert((heif_get_encoder_descriptors(f, NULL, ed, 16) > 0) == enc);
  heif_context *ctx = heif_context_alloc();
  assert(ctx);
  heif_encoder *e = NULL;
  heif_error err = heif_context_get_encoder_for_format(ctx, f, &e);
  assert((err.code == heif_error_Ok) == enc);
  if (enc) {
    assert(e);
    heif_encoder_release(e);
  }
  heif_context_free(ctx);
}

int main(int argc, char **argv) {
  assert(argc == 2);
  assert(heif_get_version_number() == LIBHEIF_NUMERIC_VERSION);
  if (!strcmp(argv[1], "paths")) {
    const char *const *paths = heif_get_plugin_directories();
    assert(paths && paths[0] && paths[1] && paths[2] && !paths[3]);
#ifdef _WIN32
    assert(!strcmp(paths[0], "C:\\Plugins One"));
    assert(!strcmp(paths[2], "D:\\Plugins Two"));
#else
    assert(!strcmp(paths[0], "/tmp/Plugins One"));
    assert(!strcmp(paths[2], "/tmp/Plugins Two"));
#endif
    assert(!*paths[1]);
    heif_free_plugin_directories(paths);
  } else {
    assert(strlen(argv[1]) == 4);
    codec(heif_compression_HEVC, argv[1][0] == '1', argv[1][1] == '1');
    codec(heif_compression_AV1, argv[1][2] == '1', argv[1][3] == '1');
  }
  printf("%s %s ok\n", heif_get_version(), argv[1]);
}
