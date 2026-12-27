// SPDX-License-Identifier: LGPL-3.0-or-later
// Two real plugins, three paths. Keep the session alive across final removal.
#include <assert.h>
#include <libheif/heif.h>
#include <libheif/heif_plugin.h>
#include <stdio.h>

static const heif_plugin_info* scan(const char* dir) {
  const heif_plugin_info* list[2] = {NULL, NULL};
  int n = -1;
  assert(!heif_load_plugins(dir, list, &n, 2).code);
  assert(n == 1 && list[0] && !list[1]);
  return list[0];
}
static const heif_encoder_descriptor* find(const char* id, int expected) {
  const heif_encoder_descriptor* desc[2] = {NULL, NULL};
  assert(heif_get_encoder_descriptors(heif_compression_AV1, id, desc, 2) == expected);
  return desc[0];
}
int main(int argc, char** argv) {
  assert(argc == 5);
  assert(!heif_init(NULL).code);
  for (int i = 0; i < 2; ++i) {
    const heif_plugin_info* a = scan(argv[1+i]);
    const heif_plugin_info* b = scan(argv[3]);
    assert(a != b && a == scan(argv[2-i]));
    const heif_plugin_info* third = NULL;
    assert(!heif_load_plugin(argv[4], &third).code && a == third);
    heif_context* ctx = heif_context_alloc();
    heif_encoder* encoder = NULL;
    assert(ctx && !heif_context_get_encoder(ctx, find("paths-a", 1), &encoder).code);
    assert(encoder && find("paths-b", 1));
    if (i) assert(!heif_unload_plugin(b).code);
    assert(!heif_unload_plugin(a).code && find("paths-a", 1));
    assert(!heif_unload_plugin(third).code && find("paths-a", 1));
    assert(!heif_unload_plugin(a).code);
    find("paths-a", 0);
    find("paths-b", 1-i);
    if (!i) assert(!heif_unload_plugin(b).code);
    find("paths-b", 0);
    assert(!heif_encoder_set_lossy_quality(encoder, 31).code);
    heif_encoder_release(encoder);
    heif_context_free(ctx);
  }
  heif_deinit();
  puts("P18: two plugin directories, aliased module, both removal orders and retained sessions OK");
}
