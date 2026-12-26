// SPDX-License-Identifier: LGPL-3.0-or-later
// A grid can be the input of another grid. Events for distinct children
// may interleave, so compare multisets parallel and exact order serial.
#define _GNU_SOURCE
#include <libheif/heif.h>
#include <dlfcn.h>
#include <sys/stat.h>
#include <assert.h>
#include <inttypes.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

struct log {
  pthread_mutex_t lock;
  pthread_t caller;
  int cancel_at, polls, caller_polls, workers;
  // These generated grids and their subtrees have at most 48 tiles.
  size_t n;
  char events[512][16];
};

static void record(struct log* e, char kind, int value) {
  assert(e->n < 512);
  int n = snprintf(e->events[e->n++], 16, "%c%d", kind, value);
  assert(n > 0 && n < 16);
}

static void begin(heif_progress_step step, int total, void* data) {
  struct log* e = data;
  assert(step == heif_progress_step_total && total > 0);
  pthread_mutex_lock(&e->lock);
  record(e, 'S', total);
  pthread_mutex_unlock(&e->lock);
}

static void update(heif_progress_step step, int value, void* data) {
  struct log* e = data;
  assert(step == heif_progress_step_total && value >= 0);
  pthread_mutex_lock(&e->lock);
  if (value > 0 && !pthread_equal(e->caller, pthread_self())) ++e->workers;
  record(e, 'P', value);
  pthread_mutex_unlock(&e->lock);
}

static void finish(heif_progress_step step, void* data) {
  struct log* e = data;
  assert(step == heif_progress_step_total);
  pthread_mutex_lock(&e->lock);
  record(e, 'E', 0);
  pthread_mutex_unlock(&e->lock);
}

static int poll_cancel(void* data) {
  struct log* e = data;
  pthread_mutex_lock(&e->lock);
  // In a nested parallel graph the inner polls may interleave with
  // the caller. A negative target selects only polls on the caller.
  ++e->polls;
  int stop = e->cancel_at < 0
           ? pthread_equal(e->caller, pthread_self()) && ++e->caller_polls == -e->cancel_at
           : e->polls == e->cancel_at;
  record(e, 'C', stop);
  pthread_mutex_unlock(&e->lock);
  return stop;
}

static int compare(const void* a, const void* b) { return strcmp(a, b); }

static uint64_t checksum(const heif_image* image) {
  size_t stride;
  const uint8_t* p = heif_image_get_plane_readonly2(image, heif_channel_interleaved, &stride);
  size_t w = (size_t)heif_image_get_primary_width(image) * 4;
  const int h = heif_image_get_primary_height(image);
  assert(p && w && stride >= w && h > 0);
  uint64_t hash = UINT64_C(14695981039346656037);
  for (int y = 0; y < h; ++y)
    for (size_t x = 0; x < w; ++x)
      hash = (hash ^ p[y * stride + x]) * UINT64_C(1099511628211);
  return hash;
}

int main(int argc, char** argv) {
  assert(argc == 6);
  Dl_info info;
  struct stat a, b;
  assert(dladdr((void*)heif_decode_image, &info) && info.dli_fname);
  assert(!stat(info.dli_fname, &a) && !stat(argv[1], &b));
  assert(a.st_dev == b.st_dev && a.st_ino == b.st_ino);
  assert(!heif_init(NULL).code);
  int threads = atoi(argv[3]);
  struct log e = { .lock = PTHREAD_MUTEX_INITIALIZER, .caller = pthread_self(),
                   .cancel_at = atoi(argv[4]) };
  heif_context* ctx = heif_context_alloc();
  assert(ctx);
  heif_context_set_max_decoding_threads(ctx, threads);
  assert(!heif_context_read_from_file(ctx, argv[2], NULL).code);
  heif_image_handle* h = NULL;
  assert(!heif_context_get_primary_image_handle(ctx, &h).code && h);
  heif_context_free(ctx);
  heif_decoding_options* o = heif_decoding_options_alloc();
  assert(o);
  o->num_codec_threads = 1;
  o->start_progress = begin;
  o->on_progress = update;
  o->end_progress = finish;
  o->cancel_decoding = poll_cancel;
  o->progress_user_data = &e;
  o->strict_decoding = atoi(argv[5]);
  heif_image* image = NULL;
  heif_error rc = heif_decode_image(h, &image, heif_colorspace_RGB,
                                    heif_chroma_interleaved_RGBA, o);
  assert((rc.code == 0) == (image != NULL));
  heif_decoding_options_free(o);
  heif_image_handle_release(h);
  int warnings = image ? heif_image_get_decoding_warnings(image, 0, NULL, 0) : 0;
  printf("%d,%d,%016" PRIx64 ",%d,", rc.code, rc.subcode, image ? checksum(image) : 0, warnings);
  for (int k = 0; k < warnings; k++) {
    heif_error warning;
    assert(heif_image_get_decoding_warnings(image, k, &warning, 1) == 1);
    printf("%s%d/%d", k ? "+" : "", warning.code, warning.subcode);
  }
  printf(",%d,%d,", e.polls, e.workers);
  if (threads > 0) qsort(e.events, e.n, sizeof(e.events[0]), compare);
  for (size_t i = 0; i < e.n; i++) printf("%s%s", i ? " " : "", e.events[i]);
  putchar('\n');
  assert(!pthread_mutex_destroy(&e.lock));
  if (image) heif_image_release(image);
  heif_deinit();
}
