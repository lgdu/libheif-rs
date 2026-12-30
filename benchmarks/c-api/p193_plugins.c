// SPDX-License-Identifier: LGPL-3.0-or-later
// Build this file as two modules and as one C client. Counters belong to
// the application so they survive unloading without pinning the modules.
#define _GNU_SOURCE
#include <assert.h>
#ifdef _WIN32
#include <windows.h>
#define EXPORTED __declspec(dllexport)
#else
#include <dlfcn.h>
#define EXPORTED
#endif
#include <libheif/heif.h>
#include <libheif/heif_plugin.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <time.h>

struct events {
  atomic_int starts, stops, active, sessions;
};
static const char* const ids[] = {"p193-a", "p193-b"};

#ifdef MODULE
#ifdef _WIN32
static struct events* logs;
#else
extern struct events events[2];
static struct events* const logs = &events[MODULE];
#endif
static void start(void) {
#ifdef _WIN32
  // Resolve the client's counters on each load, with no import library
  // or extra dependency holding the DLL open.
  struct events* all = (struct events*)(void*)GetProcAddress(GetModuleHandleW(NULL), "events");
  assert(all);
  logs = all + MODULE;
#endif
  assert(!atomic_exchange(&logs->active, 1));
  ++logs->starts;
  // Exercise callback re-entry. The registering module is not visible yet.
  assert(!heif_get_encoder_descriptors(heif_compression_AV1, ids[MODULE], NULL, 0));
  // Enlarge the first-load race window, without relying on sleep for ordering.
#ifdef _WIN32
  Sleep(1);
#else
  nanosleep(&(struct timespec){.tv_nsec = 1000000}, NULL);
#endif
}
static void stop(void) {
  assert(!logs->sessions);
  assert(atomic_exchange(&logs->active, 0));
  ++logs->stops;
}
static const char* name(void) { return ids[MODULE]; }
static heif_error create(void** p) {
  assert(logs->active);
  ++logs->sessions;
  *p = malloc(sizeof(int));
  assert(*p);
  return (heif_error){0};
}
static void release(void* p) {
  assert(logs->active);
  assert(--logs->sessions >= 0);
  free(p);
}
static heif_error set(void* p, int q) {
  assert(logs->active);
  *(int*)p = q;
  return (heif_error){0};
}
static heif_error get(void* p, const char* key, int* q) {
  assert(!strcmp(key, "quality"));
  assert(logs->active);
  *q = *(int*)p;
  return (heif_error){0};
}
static heif_encoder_plugin encoder = {
  .plugin_api_version = 4, .compression_format = heif_compression_AV1,
  .id_name = MODULE ? "p193-b" : "p193-a", .priority = 1, .supports_lossy_compression = 1,
  .get_plugin_name = name, .init_plugin = start, .cleanup_plugin = stop,
  .new_encoder = create, .free_encoder = release,
  .set_parameter_quality = set, .get_parameter_integer = get
};
EXPORTED heif_plugin_info plugin_info = {1, heif_plugin_type_encoder, &encoder, NULL};

#else
EXPORTED struct events events[2];
enum { workers = 8, rounds = 16 };
// macOS has pthread condition variables but no pthread_barrier_t. Keep
// arrivals in separate generations even when the next wave starts early.
static pthread_mutex_t mutex = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t cond = PTHREAD_COND_INITIALIZER;
static int waiting, generation;
static void barrier(void) {
  assert(!pthread_mutex_lock(&mutex));
  const int current = generation;
  if (++waiting == workers + 1) {
    waiting = 0;
    ++generation;
    assert(!pthread_cond_broadcast(&cond));
  } else {
    while (generation == current) assert(!pthread_cond_wait(&cond, &mutex));
  }
  assert(!pthread_mutex_unlock(&mutex));
}
struct request {
  const char* path;
  int scan;
  const heif_plugin_info* info;
};
static const heif_encoder_descriptor* find(int i, int expected) {
  const heif_encoder_descriptor* desc[2] = {NULL, NULL};
  assert(heif_get_encoder_descriptors(heif_compression_AV1, ids[i], desc, 2) == expected);
  return desc[0];
}
static heif_encoder* open_session(heif_context* ctx, int i) {
  heif_encoder* session = NULL;
  assert(!heif_context_get_encoder(ctx, find(i, 1), &session).code && session);
  return session;
}
static void check(heif_encoder* enc, int quality) {
  int out = -1;
  assert(!heif_encoder_set_lossy_quality(enc, quality).code);
  assert(!heif_encoder_get_parameter_integer(enc, "quality", &out).code && out == quality);
}
static void* run(void* arg) {
  struct request* r = arg;
  barrier();
  if (r->scan) {
    const heif_plugin_info* list[2] = {NULL, NULL};
    int n = 0;
    assert(!heif_load_plugins(r->path, list, &n, 2).code);
    assert(n == 1 && list[0] && !list[1]);
    r->info = list[0];
  } else {
    assert(!heif_load_plugin(r->path, &r->info).code && r->info);
  }
  barrier();
  barrier();
  assert(!heif_unload_plugin(r->info).code);
  return NULL;
}
#include "p217_lifecycle.h"
int main(int argc, char** argv) {
  assert(argc == 10);
#ifdef _WIN32
  HMODULE owner = GetModuleHandleW(L"heif.dll");
  char actual[MAX_PATH], expected[MAX_PATH];
  assert(owner && GetModuleFileNameA(owner, actual, MAX_PATH) < MAX_PATH);
  assert(_fullpath(expected, argv[1], MAX_PATH) && !_stricmp(actual, expected));
  assert(SetEnvironmentVariableA("LIBHEIF_PLUGIN_PATH", argv[9]));
#else
  Dl_info owner;
  struct stat a, b;
  assert(dladdr((void*)heif_init, &owner));
  assert(!stat(owner.dli_fname, &a) && !stat(argv[1], &b));
  assert(a.st_dev == b.st_dev && a.st_ino == b.st_ino);
  assert(!setenv("LIBHEIF_PLUGIN_PATH", argv[9], 1));
#endif
  int discovery = atoi(argv[2]);
  char** dirs = argv + 3;
  for (int j = 1; j <= rounds; ++j) {
    assert(!heif_init(NULL).code && !heif_init(NULL).code);
    heif_deinit();
    heif_context* ctx = heif_context_alloc();
    assert(ctx);
    for (int i = 0; i < 2; ++i) find(i, discovery);
    struct request req[workers];
    pthread_t threads[workers];
    for (int k = 0; k < workers; ++k) {
      // Two directories, two parent-directory aliases and direct loads.
      req[k] = (struct request){dirs[k < 4 ? k : 4 + k % 2], k < 4, NULL};
      assert(!pthread_create(&threads[k], NULL, run, &req[k]));
    }
    barrier();
    barrier();
    heif_encoder* old[2];
    for (int i = 0; i < 2; ++i) {
      for (int k = i; k < workers; k += 2) assert(req[k].info == req[i].info);
      assert(events[i].starts == j && events[i].stops == j - 1);
      if (discovery) assert(!heif_unload_plugin(req[i].info).code);
      old[i] = open_session(ctx, i);
    }
    barrier();
    for (int i = 0; i < 2; ++i) check(old[i], j);
    for (int k = 0; k < workers; ++k) assert(!pthread_join(threads[k], NULL));
    for (int k = 0; k < 2; ++k) {
      int i = (k + j) % 2;
      find(i, 0);
      check(old[i], 48);
      // The visible registration has gone. Reattach the still-live module
      // without a second global init, then retire its two sessions in turn.
      const heif_plugin_info* again = NULL;
      assert(!heif_load_plugin(dirs[4+i], &again).code && again == req[i].info);
      heif_encoder* fresh = open_session(ctx, i);
      assert(events[i].starts == j && events[i].sessions == 2);
      assert(!heif_unload_plugin(again).code);
      find(i, 0);
      check(fresh, 88);
      check(old[i], 89);
      heif_encoder_release(old[i]);
      assert(events[i].stops == j - 1);
      check(fresh, 90);
      heif_encoder_release(fresh);
      assert(events[i].stops == j && !events[i].active);
#ifdef _WIN32
      assert(!GetModuleHandleW(i ? L"p193-b.dll" : L"p193-a.dll"));
#else
      assert(!dlopen(dirs[4+i], RTLD_NOW | RTLD_NOLOAD));
#endif
    }
    heif_context_free(ctx);
    heif_deinit();
  }
  int starts = events[0].starts + events[1].starts;
  int stops = events[0].stops + events[1].stops;
  across_shutdown(discovery, dirs);
  assert(!pthread_cond_destroy(&cond));
  assert(!pthread_mutex_destroy(&mutex));
  printf("%d,%d,%d,%d,%d,%d\n", discovery, rounds, workers, starts, stops, rounds * 4);
}
#endif
