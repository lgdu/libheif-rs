// SPDX-License-Identifier: LGPL-3.0-or-later
// Exercise the installed 1.23.7 option structs with the same binary on both DSOs.
#define _GNU_SOURCE
#include <libheif/heif.h>
#include <dlfcn.h>
#include <stdlib.h>
#include <sys/stat.h>
#include <assert.h>
#include <inttypes.h>
#include <stdio.h>
#include <string.h>

static const char* fixture;
static const char* input;

struct events {
  int start, max, progress, last, end, cancel, cancel_at;
};

static void start(heif_progress_step step, int max, void* data) {
  struct events* e = data;
  assert(step == heif_progress_step_total && max > 0 && e->start == e->end);
  ++e->start;
  e->max = max;
  e->last = -1;
}

static void progress(heif_progress_step step, int value, void* data) {
  struct events* e = data;
  assert(step == heif_progress_step_total && e->start == e->end + 1);
  assert(value == e->last + 1 && value <= e->max);
  ++e->progress;
  e->last = value;
}

static void end(heif_progress_step step, void* data) {
  struct events* e = data;
  assert(step == heif_progress_step_total && e->start == e->end + 1);
  assert(e->last == e->max || e->cancel == e->cancel_at);
  ++e->end;
}

static int cancel(void* data) {
  struct events* e = data;
  return ++e->cancel == e->cancel_at;
}

// Hash visible rows of all present channels in channel order. The full
// corpus test additionally compares separate digests for each plane.
static uint64_t pixels(heif_image* image) {
  const heif_channel channels[] = { heif_channel_Y, heif_channel_Cb,
    heif_channel_Cr, heif_channel_R, heif_channel_G, heif_channel_B,
    heif_channel_Alpha, heif_channel_interleaved };
  uint64_t hash = UINT64_C(14695981039346656037);
  for (size_t i = 0; i < sizeof(channels) / sizeof(*channels); ++i) {
    heif_channel c = channels[i];
    if (!heif_image_has_channel(image, c)) continue;
    int w = heif_image_get_width(image, c), h = heif_image_get_height(image, c);
    int bits = heif_image_get_bits_per_pixel(image, c);
    assert(w > 0 && h > 0 && bits > 0 && bits <= 64 && bits % 8 == 0);
    size_t stride = 0, row = (size_t)w * (bits / 8);
    const uint8_t* p = heif_image_get_plane_readonly2(image, c, &stride);
    assert(p && stride >= row);
    for (int y = 0; y < h; ++y)
      for (size_t x = 0; x < row; ++x)
        hash = (hash ^ p[y * stride + x]) * UINT64_C(1099511628211);
  }
  return hash;
}

// Both fixed upstream crop fixtures signal full range in the bitstream
// and colr. Change just one field in memory. Strict decoding distinguishes
// a reserved bitstream value from an unknown container profile.
static void read_sample(heif_context* ctx, const char* name) {
  const int range = !strncmp(name, "range_", 6);
  const int colr = !strncmp(name, "colr_", 5);
  const int vui = !strncmp(name, "vui_", 4);
  if (!range && !colr && !vui) {
    assert(!heif_context_read_from_file(ctx, input, NULL).code);
    return;
  }
  FILE* fp = fopen(input, "rb");
  assert(fp);
  uint8_t data[4096];
  const size_t n = fread(data, 1, sizeof(data), fp);
  assert(n && feof(fp) && !ferror(fp));
  fclose(fp);
  int found = 0;
  for (size_t i = 0; i + 15 <= n; ++i) {
    if (vui) {
      // The HEVC SPS of clap_cropped.heic signals 1/13/6, shifted
      // left by one bit. Select reserved matrix 3 instead of 6.
      if (memcmp(data + i, "\x02\x1a\x0c", 3)) continue;
      data[i + 2] = 0x06;
    } else {
      if (memcmp(data + i, "colrnclx", 8)) continue;
      assert(data[i + 9] == 1 && data[i + 14] == 0x80);
      if (colr) data[i + 9] = 255;
      else data[i + 14] = 0;
    }
    assert(!found);
    found = 1;
  }
  assert(found);
  assert(!heif_context_read_from_memory(ctx, data, n, NULL).code);
}

static void decode_handle(heif_image_handle* h, const char* name, heif_chroma chroma,
                          heif_decoding_options* o, int expected) {
  heif_image* image = NULL;
  heif_colorspace space = chroma == heif_chroma_undefined ?
                          heif_colorspace_undefined : heif_colorspace_RGB;
  heif_error status = heif_decode_image(h, &image, space, chroma, o);
  assert((image != NULL) == (status.code == heif_error_Ok));
  if ((int)status.code != expected)
    fprintf(stderr, "%s %s: %d/%d %s\n", fixture, name, status.code, status.subcode, status.message);
  assert((int)status.code == expected);
  int w = 0, height = 0, bits = 0;
  uint64_t hash = 0;
  if (image) {
    w = heif_image_get_primary_width(image);
    height = heif_image_get_primary_height(image);
    heif_channel c = heif_image_has_channel(image, heif_channel_interleaved)
                     ? heif_channel_interleaved : heif_channel_Y;
    bits = heif_image_get_bits_per_pixel_range(image, c);
    hash = pixels(image);
    heif_image_release(image);
  }
  struct events empty = {0};
  const struct events* e = o && o->progress_user_data ? o->progress_user_data : &empty;
  printf("%s,%s,%d,%d,%d,%d,%d,%016" PRIx64 ",%d,%d,%d,%d,%d,%d\n",
         fixture, name, status.code, status.subcode, w, height, bits, hash,
         e->start, e->max, e->progress, e->last, e->end, e->cancel);
}

// Decoder ID selection can be cached on first decode. Independent
// contexts keep the test cases order-independent.
static void decode(const char* name, heif_chroma chroma,
                   heif_decoding_options* o, int expected) {
  heif_context* ctx = heif_context_alloc();
  assert(ctx);
  heif_context_set_max_decoding_threads(ctx, 0);
  read_sample(ctx, name);
  heif_image_handle* h = NULL;
  assert(!heif_context_get_primary_image_handle(ctx, &h).code);
  heif_context_free(ctx);
  decode_handle(h, name, chroma, o, expected);
  heif_image_handle_release(h);
}

static void decoder_binding(void) {
  heif_context* ctx = heif_context_alloc();
  heif_decoding_options* o = heif_decoding_options_alloc();
  heif_image_handle *first = NULL, *second = NULL;
  const heif_chroma native = heif_chroma_undefined;
  assert(ctx && o);
  assert(!heif_context_read_from_file(ctx, input, NULL).code);
  assert(!heif_context_get_primary_image_handle(ctx, &first).code);
  assert(!heif_context_get_primary_image_handle(ctx, &second).code);
  o->decoder_id = "no-such-plugin";
  decode_handle(first, "unbound_id", native, o, heif_error_Plugin_loading_error);
  o->decoder_id = NULL;
  decode_handle(first, "bind_default", native, o, 0);
  heif_image_handle_release(first);
  o->decoder_id = "no-such-plugin";
  decode_handle(second, "bound_other_handle", native, o, 0);
  heif_image_handle_release(second);
  assert(!heif_context_read_from_file(ctx, input, NULL).code);
  assert(!heif_context_get_primary_image_handle(ctx, &first).code);
  decode_handle(first, "unbound_after_reread", native, o, heif_error_Plugin_loading_error);
  heif_image_handle_release(first);
  heif_decoding_options_free(o);
  heif_context_free(ctx);
}

static void callbacks(int grid) {
  struct events e = {0};
  heif_decoding_options* o = heif_decoding_options_alloc();
  assert(o);
  o->start_progress = start;
  o->on_progress = progress;
  o->end_progress = end;
  o->cancel_decoding = cancel;
  o->progress_user_data = &e;
  decode("progress", heif_chroma_undefined, o, 0);
  if (grid) {
    assert(e.start > 0 && e.start == e.end && e.cancel > 0);
    assert(e.progress == e.start + e.cancel);
  } else {
    assert(!e.start && !e.progress && !e.end && !e.cancel);
  }
  e = (struct events){ .cancel_at = 1 };
  decode("cancel", heif_chroma_interleaved_RGB, o, grid ? heif_error_Canceled : 0);
  if (grid) assert(e.start == 1 && e.progress == 2 && e.end == 1 && e.cancel == 1);
  e = (struct events){ .cancel_at = 1 };
  o->version = 5;
  decode("v5_no_cancel", heif_chroma_undefined, o, 0);
  assert(!e.cancel);
  heif_decoding_options_free(o);
}

// Check every uint16_t input against the documented CICP codes and the
// reference's per-field error + reset-to-unspecified behavior.
static void profile_setters(void) {
  heif_color_profile_nclx profile = { .version = 1 };
  for (uint32_t n = 0; n <= UINT16_MAX; ++n) {
    const int primaries = n == 1 || n == 2 || (n >= 4 && n <= 12) || n == 22;
    const int transfer = n == 1 || n == 2 || (n >= 4 && n <= 18);
    const int matrix = n <= 2 || (n >= 4 && n <= 14);
    heif_error status = heif_nclx_color_profile_set_color_primaries(&profile, n);
    assert(status.code == (primaries ? 0 : heif_error_Invalid_input));
    assert(status.subcode == (primaries ? 0 : heif_suberror_Unknown_NCLX_color_primaries));
    status = heif_nclx_color_profile_set_transfer_characteristics(&profile, n);
    assert(status.code == (transfer ? 0 : heif_error_Invalid_input));
    assert(status.subcode == (transfer ? 0 : heif_suberror_Unknown_NCLX_transfer_characteristics));
    status = heif_nclx_color_profile_set_matrix_coefficients(&profile, n);
    assert(status.code == (matrix ? 0 : heif_error_Invalid_input));
    assert(status.subcode == (matrix ? 0 : heif_suberror_Unknown_NCLX_matrix_coefficients));
    assert(profile.color_primaries == (primaries ? n : 2));
    assert(profile.transfer_characteristics == (transfer ? n : 2));
    assert(profile.matrix_coefficients == (matrix ? n : 2));
  }
}

static void options(int avif) {
  heif_decoding_options* o = heif_decoding_options_alloc();
  assert(o);
  heif_decoding_options defaults = *o;
  const heif_chroma rgb = heif_chroma_interleaved_RGB;
  const heif_chroma native = heif_chroma_undefined;
  decode("null", native, NULL, 0);
  decode("defaults", native, o, 0);
  o->ignore_transformations = 1;
  decode("ignore_transformations", native, o, 0);
  *o = defaults;
  o->convert_hdr_to_8bit = 1;
  decode("convert_hdr_to_8bit", native, o, 0);
  *o = defaults;
  o->strict_decoding = 1;
  decode("strict", native, o, 0);
  *o = defaults;
  o->decoder_id = avif ? "dav1d" : "libde265";
  decode("decoder_id", native, o, 0);
  o->decoder_id = avif ? "libde265" : "dav1d";
  decode("wrong_codec", native, o, heif_error_Plugin_loading_error);
  o->decoder_id = "no-such-plugin";
  decode("missing_decoder", native, o, heif_error_Plugin_loading_error);
  o->version = 3;
  decode("v3_no_decoder_id", native, o, 0);
  *o = defaults;
  decode("rgb", rgb, o, 0);
  heif_color_conversion_options* c = &o->color_conversion_options;
  c->preferred_chroma_downsampling_algorithm = heif_chroma_downsampling_nearest_neighbor;
  c->preferred_chroma_upsampling_algorithm = heif_chroma_upsampling_nearest_neighbor;
  c->only_use_preferred_chroma_algorithm = 1;
  decode("nearest", rgb, o, 0);
  heif_color_conversion_options_set_defaults(c);
  decode("bilinear", rgb, o, 0);
  *o = defaults;
  o->ignore_sequence_editlist = 1;
  decode("ignore_sequence_editlist", native, o, 0);
  *o = defaults;
  o->num_library_threads = 2;
  decode("library_threads", native, o, 0);
  o->num_codec_threads = 2;
  decode("codec_threads", native, o, 0);
  if (avif) {
    o->num_codec_threads = 257;
    decode("codec_threads_excess", native, o, heif_error_Decoder_plugin_error);
  }
  *o = defaults;
  o->autocorrect_broken_input = 1;
  decode("autocorrect", rgb, o, 0);
  *o = defaults;
  o->output_image_nclx_profile_passthrough = 1;
  decode("passthrough", native, o, 0);
  heif_color_profile_nclx* profile = heif_nclx_color_profile_alloc();
  assert(profile && profile->version == 1 && profile->color_primaries == 1 &&
         profile->transfer_characteristics == 13 && profile->matrix_coefficients == 6 &&
         profile->full_range_flag == 1);
  o->output_image_nclx_profile = profile;
  decode("explicit_over_passthrough", native, o, 0);
  o->output_image_nclx_profile_passthrough = 0;
  decode("explicit_srgb", native, o, 0);
  *o = defaults;
  decode("range_rgb", rgb, o, 0);
  o->autocorrect_broken_input = 1;
  decode("range_corrected_rgb", rgb, o, 0);
  o->version = 8;
  decode("range_v8_no_correction", rgb, o, 0);
  *o = defaults;
  decode("range_default", native, o, 0);
  o->output_image_nclx_profile_passthrough = 1;
  decode("range_passthrough", native, o, 0);
  o->version = 9;
  decode("range_v9_no_passthrough", native, o, 0);
  o->version = 10;
  o->output_image_nclx_profile = profile;
  decode("range_explicit_override", native, o, 0);
  *o = defaults;
  o->output_image_nclx_profile_passthrough = 1;
  decode("colr_permissive", native, o, 0);
  o->strict_decoding = 1;
  decode("colr_strict", native, o, 0);
  if (!avif) {
    *o = defaults;
    decode("vui_permissive", native, o, 0);
    o->strict_decoding = 1;
    decode("vui_strict", native, o, heif_error_Invalid_input);
  }
  heif_decoding_options_free(o);
  heif_nclx_color_profile_free(profile);
}

// Compare all RGB(A) layouts, including 8-bit sources promoted to
// wide words. An RGBA target keeps its coverage even with a background.
static void packed_backgrounds(heif_decoding_options* o) {
  const struct {
    const char* name;
    heif_chroma chroma;
  } layouts[] = {
    { "rgba8", heif_chroma_interleaved_RGBA },
    { "rgb_be", heif_chroma_interleaved_RRGGBB_BE },
    { "rgb_le", heif_chroma_interleaved_RRGGBB_LE },
    { "rgba_be", heif_chroma_interleaved_RRGGBBAA_BE },
    { "rgba_le", heif_chroma_interleaved_RRGGBBAA_LE },
  };
  const struct {
    const char* name;
    heif_alpha_composition_mode mode;
  } modes[] = {
    { "none", heif_alpha_composition_mode_none },
    { "solid", heif_alpha_composition_mode_solid_color },
    { "checkerboard", heif_alpha_composition_mode_checkerboard },
  };
  for (size_t i = 0; i < sizeof(layouts) / sizeof(*layouts); ++i) {
    for (size_t j = 0; j < sizeof(modes) / sizeof(*modes); ++j) {
      char label[32];
      int n = snprintf(label, sizeof(label), "%s_%s", layouts[i].name, modes[j].name);
      assert(n > 0 && (size_t)n < sizeof(label));
      o->color_conversion_options_ext->alpha_composition_mode = modes[j].mode;
      decode(label, layouts[i].chroma, o, 0);
    }
  }
}

static void composition(void) {
  heif_decoding_options* o = heif_decoding_options_alloc();
  heif_color_conversion_options_ext* src = heif_color_conversion_options_ext_alloc();
  heif_color_conversion_options_ext* dst = heif_color_conversion_options_ext_alloc();
  assert(src && dst && o && src->version == 1 && !src->alpha_composition_mode);
  assert(src->background_red == 0xffff && src->background_green == 0xffff &&
         src->background_blue == 0xffff && src->secondary_background_red == 0xcccc &&
         src->secondary_background_green == 0xcccc && src->secondary_background_blue == 0xcccc &&
         src->checkerboard_square_size == 16);
  const heif_chroma rgb = heif_chroma_interleaved_RGB;
  o->color_conversion_options_ext = dst;
  decode("none", rgb, o, 0);
  src->alpha_composition_mode = heif_alpha_composition_mode_solid_color;
  src->background_red = 0xf123;
  src->background_green = 0x8123;
  src->background_blue = 0x4567;
  src->secondary_background_red = 0x1579;
  src->secondary_background_green = 0x8765;
  src->secondary_background_blue = 0xdef0;
  src->checkerboard_square_size = 7;
  heif_color_conversion_options_ext_copy(dst, NULL);
  assert(!dst->alpha_composition_mode);
  src->version = 0;
  heif_color_conversion_options_ext_copy(dst, src);
  assert(!dst->alpha_composition_mode);
  src->version = 1;
  dst->version = 2;
  heif_color_conversion_options_ext_copy(dst, src);
  assert(dst->version == 2 && dst->alpha_composition_mode == src->alpha_composition_mode);
  assert(dst->background_red == src->background_red && dst->background_green == src->background_green &&
         dst->background_blue == src->background_blue && dst->secondary_background_red == src->secondary_background_red &&
         dst->secondary_background_green == src->secondary_background_green &&
         dst->secondary_background_blue == src->secondary_background_blue && dst->checkerboard_square_size == 7);
  dst->version = 1;
  decode("solid", rgb, o, 0);
  dst->alpha_composition_mode = heif_alpha_composition_mode_checkerboard;
  decode("checkerboard", rgb, o, 0);
  packed_backgrounds(o);
  o->version = 6;
  decode("v6_no_background", rgb, o, 0);
  heif_decoding_options_free(o);
  heif_color_conversion_options_ext_free(src);
  heif_color_conversion_options_ext_free(dst);
}

int main(int argc, char** argv) {
  assert(argc == 3);
  const char* provider = getenv("HEIF_OPTIONS_PROVIDER");
  if (provider) {
    Dl_info info;
    struct stat a, b;
    assert(dladdr((void*)heif_decode_image, &info) && info.dli_fname);
    assert(!stat(info.dli_fname, &a) && !stat(provider, &b));
    assert(a.st_dev == b.st_dev && a.st_ino == b.st_ino);
  }
  fixture = argv[1];
  input = argv[2];
  assert(!heif_init(NULL).code);
  if (!strcmp(fixture, "alpha")) composition();
  else if (!strcmp(fixture, "grid") || !strcmp(fixture, "grid-sofa") ||
           !strcmp(fixture, "grid-alpha") || !strcmp(fixture, "grid-gain")) callbacks(1);
  else {
    assert(!strcmp(fixture, "heic") || !strcmp(fixture, "avif"));
    profile_setters();
    options(!strcmp(fixture, "avif"));
    decoder_binding();
    callbacks(0);
  }
  heif_deinit();
  return 0;
}
