// SPDX-License-Identifier: LGPL-3.0-or-later
// Compile once with the installed libheif C headers, run with either DSO.
#include <libheif/heif.h>
#include <assert.h>
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static void check(heif_error e) {
  assert(e.code == heif_error_Ok && !e.subcode && e.message);
}

static void failure(const char* name, heif_error e) {
  assert(e.code && e.message);
  printf("error,%s,%d,%d\n", name, e.code, e.subcode);
}

static void progress(heif_progress_step step, int n, void* user) {
  (void)step; (void)n; (void)user;
}
static void end(heif_progress_step step, void* user) { (void)step; (void)user; }
static int cancel(void* user) { (void)user; return 0; }

static void options(void) {
  heif_decoding_options* src = heif_decoding_options_alloc();
  assert(src && src->version == 10);
  assert(!src->ignore_transformations && !src->convert_hdr_to_8bit &&
         !src->strict_decoding && !src->decoder_id && !src->start_progress &&
         !src->on_progress && !src->end_progress && !src->progress_user_data &&
         !src->cancel_decoding && !src->color_conversion_options_ext &&
         !src->ignore_sequence_editlist && !src->output_image_nclx_profile &&
         !src->num_library_threads && !src->num_codec_threads &&
         !src->autocorrect_broken_input && !src->output_image_nclx_profile_passthrough);
  heif_color_conversion_options* c = &src->color_conversion_options;
  assert(c->version == 1 && c->preferred_chroma_downsampling_algorithm == heif_chroma_downsampling_average &&
         c->preferred_chroma_upsampling_algorithm == heif_chroma_upsampling_bilinear &&
         !c->only_use_preferred_chroma_algorithm);
  heif_color_conversion_options_set_defaults(c);
  assert(c->version == 1 && c->only_use_preferred_chroma_algorithm);
  printf("default,color,%d,%d\n", c->preferred_chroma_downsampling_algorithm,
         c->preferred_chroma_upsampling_algorithm);
  src->ignore_transformations = 1;
  src->start_progress = src->on_progress = progress;
  src->end_progress = end;
  src->progress_user_data = src;
  src->convert_hdr_to_8bit = 1;
  src->strict_decoding = 1;
  src->decoder_id = "test";
  src->cancel_decoding = cancel;
  // Pointers are copied, never dereferenced or owned by the option object.
  src->color_conversion_options_ext = (void*)src;
  src->ignore_sequence_editlist = 1;
  src->output_image_nclx_profile = (void*)src;
  src->num_codec_threads = 3;
  src->num_library_threads = 4;
  src->autocorrect_broken_input = 1;
  src->output_image_nclx_profile_passthrough = 1;
  for (int a = 0; a <= 11; ++a) {
    for (int b = 0; b <= 11; ++b) {
      heif_decoding_options* d = heif_decoding_options_alloc();
      int n = a < b ? a : b;
      if (n > 10) n = 0;
      d->version = a;
      src->version = b;
      heif_decoding_options_copy(d, NULL);
      heif_decoding_options_copy(d, src);
      assert(d->version == a);
#define FIELD(V, NAME) assert(d->NAME == (n >= (V) ? src->NAME : 0))
      FIELD(1, ignore_transformations);
      FIELD(1, start_progress);
      FIELD(1, on_progress);
      FIELD(1, end_progress);
      FIELD(1, progress_user_data);
      FIELD(2, convert_hdr_to_8bit);
      FIELD(3, strict_decoding);
      FIELD(4, decoder_id);
      FIELD(5, color_conversion_options.only_use_preferred_chroma_algorithm);
      FIELD(6, cancel_decoding);
      FIELD(7, color_conversion_options_ext);
      FIELD(8, ignore_sequence_editlist);
      FIELD(8, output_image_nclx_profile);
      FIELD(8, num_codec_threads);
      FIELD(8, num_library_threads);
      FIELD(9, autocorrect_broken_input);
      FIELD(10, output_image_nclx_profile_passthrough);
#undef FIELD
      heif_decoding_options_free(d);
    }
  }
  heif_decoding_options_free(src);
  puts("options,copy,144,0");
}

// Digest only visible bytes. Padding and the choice of stride are private.
static void pixels(heif_image_handle* h, int components) {
  heif_image* img = NULL;
  heif_decoding_options* o = heif_decoding_options_alloc();
  o->num_codec_threads = 1;
  check(heif_decode_image(h, &img, heif_colorspace_RGB, components == 3 ?
        heif_chroma_interleaved_RGB : heif_chroma_interleaved_RGBA, o));
  heif_decoding_options_free(o);
  assert(img && !heif_image_has_channel(img, heif_channel_Y));
  assert(heif_image_get_width(img, heif_channel_Y) == -1);
  assert(heif_image_get_height(img, heif_channel_Y) == -1);
  assert(heif_image_get_bits_per_pixel(img, heif_channel_Y) == -1);
  assert(heif_image_get_bits_per_pixel_range(img, heif_channel_Y) == -1);
  assert(!heif_image_get_plane_readonly2(img, heif_channel_interleaved, NULL));
  size_t stride = 0;
  const uint8_t* p = heif_image_get_plane_readonly2(img, heif_channel_interleaved, &stride);
  int w = heif_image_get_primary_width(img), height = heif_image_get_primary_height(img);
  assert(w > 0 && height > 0 && p && stride >= (size_t)w * components);
  uint64_t hash = UINT64_C(14695981039346656037);
  for (int y = 0; y < height; ++y)
    for (size_t x = 0; x < (size_t)w * components; ++x)
      hash = (hash ^ p[y * stride + x]) * UINT64_C(1099511628211);
  printf("pixels,%" PRIu32 ",%d,%016" PRIx64 "\n", heif_image_handle_get_item_id(h), components, hash);
  heif_image_release(img);
}

int main(int argc, char** argv) {
  assert(argc == 2);
  heif_init_params init = { .version = 1 };
  check(heif_init(&init));
  check(heif_init(NULL));
  heif_deinit();
  check(heif_error_success);
  assert(strcmp(heif_error_success.message, "Success") == 0);
  options();
  heif_context* ctx = heif_context_alloc();
  assert(ctx);
  heif_item_id id = 0;
  heif_image_handle* h = NULL;
  failure("empty_id", heif_context_get_primary_image_ID(ctx, &id));
  failure("empty_handle", heif_context_get_primary_image_handle(ctx, &h));
  failure("null_id", heif_context_get_primary_image_ID(ctx, NULL));
  failure("null_handle", heif_context_get_primary_image_handle(ctx, NULL));
  failure("null_decode", heif_decode_image(NULL, NULL, heif_colorspace_RGB, heif_chroma_interleaved_RGB, NULL));
  failure("missing_file", heif_context_read_from_file(ctx, "", NULL));
  assert(!heif_context_get_number_of_top_level_images(ctx));
  heif_context_free(ctx);
  ctx = heif_context_alloc();
  int threads = heif_context_get_max_decoding_threads(NULL);
  assert(threads == heif_context_get_max_decoding_threads(ctx));
  printf("default,threads,%d,0\n", threads);
  heif_context_set_max_decoding_threads(ctx, 1);
  assert(heif_context_get_max_decoding_threads(ctx) == 1);
  check(heif_context_read_from_file(ctx, argv[1], NULL));
  check(heif_context_get_primary_image_ID(ctx, &id));
  failure("bad_id", heif_context_get_image_handle(ctx, UINT32_MAX, &h));
  assert(!h);
  failure("null_by_id", heif_context_get_image_handle(ctx, id, NULL));
  check(heif_context_get_primary_image_handle(ctx, &h));
  failure("null_out", heif_decode_image(h, NULL, heif_colorspace_RGB, heif_chroma_interleaved_RGB, NULL));
  int n = heif_context_get_number_of_top_level_images(ctx);
  assert(n == 2 && heif_context_is_top_level_image_ID(ctx, id));
  assert(!heif_context_is_top_level_image_ID(ctx, UINT32_MAX));
  heif_item_id ids[3] = {0};
  assert(heif_context_get_list_of_top_level_image_IDs(ctx, NULL, 5) == 0);
  assert(heif_context_get_list_of_top_level_image_IDs(ctx, ids, 1) == 1 && ids[1] == 0);
  assert(heif_context_get_list_of_top_level_image_IDs(ctx, ids, 3) == 2 && ids[2] == 0);
  assert(ids[0] != ids[1] && (ids[0] == id || ids[1] == id));
  printf("collection,ids,%" PRIu32 ",%" PRIu32 "\n", ids[0], ids[1]);
  heif_image_handle* other = NULL;
  check(heif_context_get_image_handle(ctx, ids[0] == id ? ids[1] : ids[0], &other));
  assert(!heif_image_handle_is_primary_image(other));
  heif_context_free(ctx);
  pixels(h, 3);
  pixels(h, 4);
  heif_image_handle_release(h);
  pixels(other, 3);
  heif_image_handle_release(other);
  heif_deinit();
  return 0;
}
