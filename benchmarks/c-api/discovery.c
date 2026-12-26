// SPDX-License-Identifier: LGPL-3.0-or-later
// Use only the installed public headers and the original libaom plugins.
#define _GNU_SOURCE
#include <assert.h>
#include <dlfcn.h>
#include <libheif/heif.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>

static void initialize(void) {
  heif_error result = heif_init(NULL);
  assert(result.code == heif_error_Ok);
}

static int count_aom(void) {
  const heif_decoder_descriptor *codecs[16];
  int count = heif_get_decoder_descriptors(heif_compression_AV1, codecs, 16);
  int found = 0;
  for (int i = 0; i < count; ++i) {
    const char *id = heif_decoder_descriptor_get_id_name(codecs[i]);
    if (id && !strcmp(id, "aom")) ++found;
  }
  return found;
}

static pthread_barrier_t ready;
static void *worker(void *arg) {
  (void)arg;
  initialize();
  pthread_barrier_wait(&ready);
  assert(count_aom() == 1);
  pthread_barrier_wait(&ready);
  heif_deinit();
  return NULL;
}

int main(int argc, char **argv) {
  assert(argc == 6);
  Dl_info info;
  struct stat a, b;
  assert(dladdr((void *)heif_init, &info));
  assert(!stat(info.dli_fname, &a) && !stat(argv[1], &b));
  assert(a.st_dev == b.st_dev && a.st_ino == b.st_ino);
  const char *mode = argv[2], *first = argv[3], *second = argv[4], *bad = argv[5];
  char *path = NULL;
  assert(asprintf(&path, "%s::%s:", first, second) > 0);
  assert(!setenv("LIBHEIF_PLUGIN_PATH", path, 1));
  if (!strcmp(mode, "paths")) {
    const char *const *dirs = heif_get_plugin_directories();
    assert(dirs && !strcmp(dirs[0], first) && !strcmp(dirs[1], ""));
    assert(!strcmp(dirs[2], second) && !dirs[3]);
    heif_free_plugin_directories(dirs);
    initialize();
    const heif_encoder_descriptor *encoders[16];
    assert(heif_get_encoder_descriptors(heif_compression_AV1, NULL, encoders, 16) == 2);
  } else if (!strcmp(mode, "nested")) {
    initialize();
    assert(!setenv("LIBHEIF_PLUGIN_PATH", bad, 1));
    initialize();
    heif_deinit();
  } else if (!strcmp(mode, "context")) {
    heif_context *ctx = heif_context_alloc();
    assert(ctx);
    heif_context_free(ctx);
    assert(!setenv("LIBHEIF_PLUGIN_PATH", bad, 1));
  } else if (!strcmp(mode, "lazy")) {
    assert(count_aom() == 1);
    assert(!setenv("LIBHEIF_PLUGIN_PATH", bad, 1));
  } else if (!strcmp(mode, "retry")) {
    assert(!setenv("LIBHEIF_PLUGIN_PATH", bad, 1));
    heif_error e = heif_init(NULL);
    printf("load-error,%d,%d\n", e.code, e.subcode);
    assert(e.code == heif_error_Plugin_loading_error && e.subcode == heif_suberror_Plugin_loading_error);
    assert(!setenv("LIBHEIF_PLUGIN_PATH", path, 1));
    initialize();
  } else if (!strcmp(mode, "threads")) {
    pthread_t threads[8];
    assert(!pthread_barrier_init(&ready, NULL, 8));
    for (int i = 0; i < 8; ++i) assert(!pthread_create(&threads[i], NULL, worker, NULL));
    for (int i = 0; i < 8; ++i) assert(!pthread_join(threads[i], NULL));
    assert(!pthread_barrier_destroy(&ready));
    initialize();
  } else if (!strcmp(mode, "configured")) {
    // The Rust build embeds this test directory as its default.
    assert(!unsetenv("LIBHEIF_PLUGIN_PATH"));
    const char *const *dirs = heif_get_plugin_directories();
    assert(dirs && !strcmp(dirs[0], second) && !dirs[1]);
    heif_free_plugin_directories(dirs);
    initialize();
    assert(count_aom() == 1);
    heif_deinit();
    free(path);
    return 0;
  } else if (!strcmp(mode, "rollback")) {
    // A failed automatic scan must not leak a reference or undo a prior explicit load.
    const heif_plugin_info *plugin = NULL;
    char *filename = NULL, *broken = NULL;
    assert(asprintf(&filename, "%s/decoder.so", second) > 0);
    assert(asprintf(&broken, "%s:%s", second, bad) > 0);
    assert(!heif_load_plugin(filename, &plugin).code && plugin);
    assert(!setenv("LIBHEIF_PLUGIN_PATH", broken, 1));
    assert(heif_init(NULL).code == heif_error_Plugin_loading_error);
    assert(!heif_unload_plugin(plugin).code);
    assert(!setenv("LIBHEIF_PLUGIN_PATH", first, 1));
    initialize();
    assert(count_aom() == 0);
    heif_deinit();
    free(filename);
    free(broken);
    free(path);
    return 0;
  } else if (!strcmp(mode, "disabled")) {
    initialize();
    assert(count_aom() == 0);
    heif_deinit();
    free(path);
    return 0;
  } else {
    abort();
  }
  assert(count_aom() == 1);
  heif_deinit();
  // Last release must discard the plugins. A new init sees only the first directory.
  assert(!setenv("LIBHEIF_PLUGIN_PATH", first, 1));
  initialize();
  assert(count_aom() == 0);
  heif_deinit();
  printf("%s,0,0\n", mode);
  free(path);
  return 0;
}
