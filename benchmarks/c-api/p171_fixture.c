// SPDX-License-Identifier: LGPL-3.0-or-later
// Build twice. The codec must execute code from a separate sibling library.
#ifdef _WIN32
#define EXPORT __declspec(dllexport)
#else
#define EXPORT __attribute__((visibility("default")))
#endif

#ifdef BUILD_HELPER
EXPORT int p171_quality(int n) { return n + 1; }
#else
#include <libheif/heif.h>
#include <libheif/heif_plugin.h>
#include <stdlib.h>
#ifdef FIXTURE_ID
static int p171_quality(int n) { return n + 1; }
#else
#define FIXTURE_ID "p171"
extern int p171_quality(int);
#endif

static const char* name(void) { return "independent P17 encoder"; }
static heif_error create(void** data) {
  *data = malloc(sizeof(int));
  if (!*data) abort();
  return (heif_error){0};
}
static heif_error quality(void* data, int n) {
  *(int*)data = p171_quality(n);
  if (*(int*)data != n + 1) abort();
  return (heif_error){0};
}
static const heif_encoder_parameter** parameters(void* data) {
  (void)data;
  static const heif_encoder_parameter* values[] = {NULL};
  return values;
}
static heif_encoder_plugin encoder = {
  .plugin_api_version = 4, .compression_format = heif_compression_AV1,
  .id_name = FIXTURE_ID, .priority = 1, .supports_lossy_compression = 1,
  .get_plugin_name = name, .new_encoder = create, .free_encoder = free,
  .set_parameter_quality = quality, .list_parameters = parameters
};
EXPORT heif_plugin_info plugin_info = {1, heif_plugin_type_encoder, &encoder, NULL};
#endif
