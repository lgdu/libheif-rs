// SPDX-License-Identifier: LGPL-3.0-or-later
// Resource limits with libheif 1.23.7's own example.heic.
#define _GNU_SOURCE
#include <libheif/heif.h>
#include <assert.h>
#include <dlfcn.h>
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>

static const heif_security_limits* global;
static const heif_security_limits* disabled;
static uint8_t* input;
static size_t length;

static void record(const char* test, uint64_t value, const char* stage, heif_error e) {
  printf("%s,%" PRIu64 ",%s,%d,%d\n", test, value, stage, e.code, e.subcode);
}

static void defaults(void) {
  global = heif_get_global_security_limits();
  disabled = heif_get_disabled_security_limits();
  assert(global && disabled && global != disabled);
  assert(global->version == 4 && disabled->version == 4);
  assert(!global->parent && !disabled->parent);
#define CHECK(field, n) do { \
  assert(global->field == (n) && disabled->field == 0); \
  record(#field, global->field, "default", heif_error_success); \
} while (0)
  CHECK(max_image_size_pixels, 32768 * 32768);
  CHECK(max_number_of_tiles, 4096 * 4096);
  CHECK(max_bayer_pattern_pixels, 256);
  CHECK(max_items, 1000);
  CHECK(max_color_profile_size, 100 << 20);
  CHECK(max_memory_block_size, UINT64_C(4) << 30);
  CHECK(max_components, 256);
  CHECK(max_iloc_extents_per_item, 32);
  CHECK(max_size_entity_group, 64);
  CHECK(max_children_per_box, 100);
  CHECK(max_total_memory, UINT64_C(4) << 30);
  CHECK(max_sample_description_box_entries, 1024);
  CHECK(max_sample_group_description_box_entries, 1024);
  CHECK(max_sequence_frames, 18000000);
  CHECK(max_number_of_file_brands, 1000);
  CHECK(max_bad_pixels, 1000);
  CHECK(max_iso23001_17_pixel_size_bytes, 256);
#undef CHECK
}

static void settings(void) {
  heif_context* ctx = heif_context_alloc();
  heif_context* other = heif_context_alloc();
  assert(ctx && other);
  heif_security_limits* dst = heif_context_get_security_limits(ctx);
  assert(dst && dst != global && dst != heif_context_get_security_limits(other));
  assert(!heif_context_get_security_limits(NULL));
  record("null_context", 0, "set", heif_context_set_security_limits(NULL, global));
  record("null_limits", 0, "set", heif_context_set_security_limits(ctx, NULL));
  for (int v = 0; v <= 5; v++) {
    heif_security_limits src = *disabled;
    src.version = (uint8_t)v;
    src.parent = disabled;
    assert(!heif_context_set_security_limits(ctx, disabled).code);
    assert(!heif_context_set_security_limits(ctx, &src).code);
    assert(heif_context_get_security_limits(ctx) == dst && dst->version == 4 && !dst->parent);
#define FIELD(field, since) assert(dst->field == (v < (since) ? global->field : src.field))
    FIELD(max_image_size_pixels, 0);
    FIELD(max_items, 0);
    FIELD(max_memory_block_size, 0);
    FIELD(max_children_per_box, 0);
    FIELD(max_total_memory, 2);
    FIELD(max_sample_description_box_entries, 2);
    FIELD(max_sample_group_description_box_entries, 2);
    FIELD(max_sequence_frames, 3);
    FIELD(max_number_of_file_brands, 3);
    FIELD(max_bad_pixels, 4);
    FIELD(max_iso23001_17_pixel_size_bytes, 4);
#undef FIELD
    record("prefix", v, "copy", heif_error_success);
  }
  assert(!heif_context_set_security_limits(ctx, global).code);
  dst->max_items = 1;
  assert(!heif_context_set_security_limits(ctx, dst).code && dst->max_items == 1);
  assert(global->max_items == 1000 && heif_context_get_security_limits(other)->max_items == 1000);
  int widths[] = { 512, -512, 0, 65536 };
  for (size_t i = 0; i < sizeof(widths)/sizeof(*widths); i++) {
    heif_context_set_maximum_image_size_limit(ctx, widths[i]);
    assert(dst->max_image_size_pixels == (uint64_t)((int64_t)widths[i] * widths[i]));
    record(widths[i] < 0 ? "negative_width" : "width",
           dst->max_image_size_pixels, "set", heif_error_success);
  }
  heif_context_free(other);
  heif_context_free(ctx);
}

static heif_error load(heif_context* ctx) {
  return heif_context_read_from_memory_without_copy(ctx, input, length, NULL);
}

static void table(const char* test, uint32_t n, int accepted) {
  heif_context* ctx = heif_context_alloc();
  heif_security_limits* s = heif_context_get_security_limits(ctx);
  if (!strcmp(test, "brands")) s->max_number_of_file_brands = n;
  else if (!strcmp(test, "items")) s->max_items = n;
  else s->max_children_per_box = n;
  heif_error err = load(ctx);
  assert(accepted ? !err.code : err.code == 6 && err.subcode == 1000);
  record(test, n, "read", err);
  heif_context_free(ctx);
}

static heif_error decode(heif_image_handle* h, heif_image** out, int yuv) {
  *out = NULL;
  heif_error err = heif_decode_image(h, out, yuv ? heif_colorspace_YCbCr : heif_colorspace_RGB,
                                     yuv ? heif_chroma_420 : heif_chroma_interleaved_RGB, NULL);
  if (err.code) {
    assert(err.code == 6 && err.subcode == 1000 && !*out);
  } else {
    assert(*out && heif_image_get_primary_width(*out) == 1280);
    assert(heif_image_get_primary_height(*out) == 854);
  }
  return err;
}

static void budget(const char* test, uint64_t limit, int accepted) {
  heif_context* ctx = heif_context_alloc();
  assert(!load(ctx).code);
  heif_image_handle* h = NULL;
  assert(!heif_context_get_primary_image_handle(ctx, &h).code);
  // A previously obtained handle must see direct writes and outlive the context.
  heif_security_limits* s = heif_context_get_security_limits(ctx);
  if (!strcmp(test, "pixels")) s->max_image_size_pixels = limit;
  else if (!strcmp(test, "block")) s->max_memory_block_size = limit;
  else s->max_total_memory = limit;
  heif_context_free(ctx);
  heif_image* image = NULL;
  heif_error err = decode(h, &image, !strcmp(test, "yuv420"));
  assert((!err.code) == accepted);
  record(test, limit, "decode", err);
  heif_image_handle_release(h);
  if (image) heif_image_release(image);
}

static void retained(uint64_t limit, int accepted, int retry) {
  heif_context* ctx = heif_context_alloc();
  assert(!load(ctx).code);
  heif_image_handle *a = NULL, *b = NULL;
  assert(!heif_context_get_primary_image_handle(ctx, &a).code);
  assert(!heif_context_get_primary_image_handle(ctx, &b).code);
  heif_security_limits limits = *global;
  limits.max_total_memory = limit;
  assert(!heif_context_set_security_limits(ctx, &limits).code);
  heif_context_free(ctx);
  heif_image *first = NULL, *next = NULL;
  assert(!decode(a, &first, 0).code);
  heif_error both = decode(b, &next, 0);
  assert((!both.code) == accepted);
  record("retained", limit, "decode", both);
  heif_image_release(first);
  if (retry) {
    assert(!next);
    heif_error again = decode(b, &next, 0);
    assert(!again.code);
    record("released", limit, "decode", again);
  }
  heif_image_handle_release(a);
  heif_image_handle_release(b);
  if (next) heif_image_release(next);
}

int main(int argc, char** argv) {
  assert(argc == 3);
  Dl_info provider;
  struct stat a, b;
  assert(dladdr((void*)heif_context_set_security_limits, &provider));
  assert(!stat(provider.dli_fname, &a) && !stat(argv[1], &b));
  assert(a.st_dev == b.st_dev && a.st_ino == b.st_ino);
  assert(!heif_init(NULL).code);
  FILE* file = fopen(argv[2], "rb");
  assert(file && !fseek(file, 0, SEEK_END));
  long size = ftell(file);
  assert(size > 0 && !fseek(file, 0, SEEK_SET));
  length = (size_t)size;
  input = malloc(length);
  assert(input && fread(input, 1, length, file) == length);
  fclose(file);
  defaults();
  settings();
  table("items", 3, 0);
  table("items", 4, 1);
  table("brands", 2, 0);
  table("brands", 3, 1);
  table("children", 4, 0);
  table("children", 5, 1);
  // The SPS codes two more rows than the declared 1280x854 image.
  budget("pixels", 1280 * 854, 0);
  budget("pixels", 1280 * 856, 1);
  budget("pixels", 0, 1);
  budget("block", 1280 * 854 * 3 + 14, 0);
  budget("block", 1280 * 854 * 3 + 15, 1);
  budget("total", 1, 0);
  budget("total", 9000000, 1);
  // Primary item, padded 4:2:0, planar RGB, and packed RGB.
  const uint64_t packed = 1280 * 854 * 3 + 15;
  const uint64_t total = 333704 + 1641005 + 3279405 + packed;
  budget("total", total - 1, 0);
  budget("total", total, 1);
  // The sample's source and target profiles differ. The reference conversion
  // goes through three full-resolution RGB planes even though both ends are YUV.
  budget("yuv420", 6895118, 0);
  budget("yuv420", 6895119, 1);
  retained(9000000, 0, 1);
  retained(total + packed - 1, 0, 0);
  retained(total + packed, 1, 0);
  free(input);
  heif_deinit();
  return 0;
}
