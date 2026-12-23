// SPDX-License-Identifier: LGPL-3.0-or-later
// Synthetic static images only. Generate and reopen the container with libheif.
#include <libheif/heif.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static void check(heif_error error) {
  if (error.code != heif_error_Ok) {
    fprintf(stderr, "reference failed: %s\n", error.message);
    exit(1);
  }
}

static void require(int ok, const char* reason) {
  if (!ok) {
    fprintf(stderr, "%s\n", reason);
    exit(1);
  }
}

// The largest uncompressed fixture (321x241 RGBA) fits in 304 KiB.
static uint8_t container[1 << 20];
static size_t length;
static heif_error append(heif_context* ctx, const void* data, size_t size, void* user) {
  (void)ctx;
  (void)user;
  require(size <= sizeof(container) - length, "unexpected fixture size");
  if (size) memcpy(container + length, data, size);
  length += size;
  return (heif_error){heif_error_Ok, heif_suberror_Unspecified, NULL};
}

enum fixture { COLLECTION, SWITCHED, PAIR, THUMB, THREE, FIVE, INVENTORY,
               TWO_THUMBS, REBOUND, AUXILIARIES, STRAIGHT, PREMULTIPLIED };
#ifndef RGBA_WIDTH
#define RGBA_WIDTH 129
#endif
#ifndef RGBA_HEIGHT
#define RGBA_HEIGHT 97
#endif
static uint8_t source_rgba[RGBA_WIDTH * RGBA_HEIGHT * 4];

static int top_count(enum fixture kind) {
  if (kind == INVENTORY) return 1000;
  if (kind == FIVE) return 5;
  if (kind == THREE || kind == REBOUND) return 3;
  return kind == PAIR || kind == COLLECTION || kind == SWITCHED || kind == TWO_THUMBS ? 2 : 1;
}

static int primary_index(enum fixture kind) {
  if (kind == INVENTORY) return 998;
  if (kind == FIVE) return 3;
  return kind == PAIR || kind == COLLECTION || kind == THREE || kind == TWO_THUMBS ? 1 : 0;
}

static int with_thumbnail(enum fixture kind) {
  return kind == COLLECTION || kind == SWITCHED || kind == THUMB;
}

static heif_image* pattern(heif_context* ctx, int w, int h, int seed, enum fixture kind) {
  heif_image* image = NULL;
  const int alpha = kind == STRAIGHT || kind == PREMULTIPLIED;
  const size_t step = alpha ? 4 : 3;
  check(heif_image_create(w, h, heif_colorspace_RGB,
                          alpha ? heif_chroma_interleaved_RGBA : heif_chroma_interleaved_RGB, &image));
  check(heif_image_add_plane_safe(image, heif_channel_interleaved, w, h, 8,
                                  heif_context_get_security_limits(ctx)));
  size_t stride;
  uint8_t* rgb = heif_image_get_plane2(image, heif_channel_interleaved, &stride);
  require(rgb && stride >= (size_t)w * step, "bad input plane");
  for (int y = 0; y < h; ++y) {
    for (int x = 0; x < w; ++x) {
      uint8_t* pixel = rgb + stride*y + step*x;
      pixel[0] = (uint8_t)(x + 91*seed);
      pixel[1] = (uint8_t)(2*y + 31*seed);
      pixel[2] = (uint8_t)((x/8 + y/8 + seed) % 2 * 255);
      if (alpha) {
        pixel[3] = x < 32 ? 0 : x >= 96 ? 255 : (uint8_t)(4*(x-32));
        if (kind == PREMULTIPLIED) {
          for (int i = 0; i < 3; ++i) pixel[i] = (uint8_t)((pixel[i]*pixel[3]+127)/255);
        }
      }
    }
  }
  if (alpha) {
    require(w == RGBA_WIDTH && h == RGBA_HEIGHT, "bad RGBA input geometry");
    for (int y = 0; y < h; ++y) memcpy(source_rgba + y*w*4, rgb + stride*y, (size_t)w*4);
    heif_image_set_premultiplied_alpha(image, kind == PREMULTIPLIED);
  }
  return image;
}

static void encode(int hevc, enum fixture kind, int lossless) {
  heif_context* ctx = heif_context_alloc();
  require(ctx != NULL, "cannot allocate encoder context");
  heif_encoder* encoder = NULL;
  check(heif_context_get_encoder_for_format(ctx,
        hevc ? heif_compression_HEVC : heif_compression_AV1, &encoder));
  if (lossless) check(heif_encoder_set_lossless(encoder, 1));
  else check(heif_encoder_set_lossy_quality(encoder, 80));
  check(heif_encoder_set_parameter_string(encoder, "chroma", lossless ? "444" : "420"));
  if (hevc) {
    check(heif_encoder_set_parameter_string(encoder, "preset", "medium"));
    check(heif_encoder_set_parameter_string(encoder, "x265:pools", "none"));
    check(heif_encoder_set_parameter_string(encoder, "x265:frame-threads", "1"));
  } else {
    check(heif_encoder_set_parameter_integer(encoder, "threads", 1));
    check(heif_encoder_set_parameter_integer(encoder, "speed", 6));
    if (lossless) check(heif_encoder_set_parameter_string(encoder, "tune", "ssim"));
  }
  heif_encoding_options* options = NULL;
  heif_color_profile_nclx* profile = NULL;
  if (lossless) {
    options = heif_encoding_options_alloc();
    profile = heif_nclx_color_profile_alloc();
    require(options && profile, "missing encoding options");
    check(heif_nclx_color_profile_set_color_primaries(profile, 1));
    check(heif_nclx_color_profile_set_transfer_characteristics(profile, 13));
    check(heif_nclx_color_profile_set_matrix_coefficients(profile, 0));
    profile->full_range_flag = 1;
    options->output_nclx_profile = profile;
    options->macOS_compatibility_workaround_no_nclx_profile = 0;
  }
  // Images 2 and 5 share dimensions but differ in their pixel data.
  static const int sizes[][2] = {{192,144}, {129,97}, {64,64}, {82,74}, {129,97}};
  const int alpha = kind == STRAIGHT || kind == PREMULTIPLIED;
  const int assign = kind == TWO_THUMBS || kind == REBOUND;
  heif_image_handle* master = NULL;
  for (int i = 0; i < (assign ? 4 : top_count(kind)); ++i) {
    heif_image* image = alpha ? pattern(ctx, RGBA_WIDTH, RGBA_HEIGHT, 1, kind) :
                                pattern(ctx, sizes[i][0], sizes[i][1], i, kind);
    heif_image_handle* handle = NULL;
    check(heif_context_encode_image(ctx, image, encoder, options, &handle));
    if (i == 0 && with_thumbnail(kind)) {
      // Insert a thumbnail before any second image to exercise noncontiguous IDs.
      heif_image_handle* thumb = NULL;
      check(heif_context_encode_thumbnail(ctx, image, handle, encoder, NULL, 97, &thumb));
      require(thumb != NULL, "missing thumbnail");
      heif_image_handle_release(thumb);
    }
    if (i > 0 && i == primary_index(kind)) check(heif_context_set_primary_image(ctx, handle));
    if (assign && i >= top_count(kind)) {
      // In 1.23.7 this function forwards the handles in reverse of the public
      // header's parameter names. Use the same order as the C++ wrapper.
      check(heif_context_assign_thumbnail(ctx, handle, master));
    }
    if (assign && i == primary_index(kind)) master = handle;
    else heif_image_handle_release(handle);
    heif_image_release(image);
  }
  if (master) heif_image_handle_release(master);
  if (options) heif_encoding_options_free(options);
  if (profile) heif_nclx_color_profile_free(profile);
  heif_writer writer = {1, append};
  check(heif_context_write(ctx, &writer, NULL));
  heif_encoder_release(encoder);
  heif_context_free(ctx);
}

static void write_bytes(const void* data, size_t size) {
  require(fwrite(data, 1, size, stdout) == size, "cannot write comparison data");
}

static void number(uint32_t n) {
  const uint8_t bytes[] = {n >> 24, n >> 16, n >> 8, n};
  write_bytes(bytes, sizeof(bytes));
}

static void pixels(heif_image_handle* handle, heif_item_id id, int lossless) {
  require(heif_image_handle_get_item_id(handle) == id, "wrong image handle");
  heif_image* image = NULL;
  check(heif_decode_image(handle, &image, heif_colorspace_RGB, heif_chroma_interleaved_RGB, NULL));
  int w = heif_image_get_primary_width(image), h = heif_image_get_primary_height(image);
  size_t stride;
  const uint8_t* rgb = heif_image_get_plane_readonly2(image, heif_channel_interleaved, &stride);
  require(rgb && w > 0 && h > 0 && stride >= (size_t)w * 3, "bad RGB8 output");
  number(id);
  number(w);
  number(h);
  for (int y = 0; y < h; ++y) write_bytes(rgb + y*stride, (size_t)w * 3);
  heif_image_release(image);

  heif_decoding_options* options = heif_decoding_options_alloc();
  require(options != NULL, "missing decoder options");
  options->output_image_nclx_profile_passthrough = 1;
  check(heif_decode_image(handle, &image, heif_colorspace_undefined, heif_chroma_undefined, options));
  heif_decoding_options_free(options);
  require(heif_image_get_colorspace(image) == heif_colorspace_YCbCr &&
          heif_image_get_chroma_format(image) == (lossless ? heif_chroma_444 : heif_chroma_420),
          "unexpected native RGB source layout");
  const heif_channel channels[] = {heif_channel_Y, heif_channel_Cb, heif_channel_Cr};
  for (int i = 0; i < 3; ++i) {
    int width = i && !lossless ? (w+1)/2 : w, height = i && !lossless ? (h+1)/2 : h;
    heif_channel channel = channels[i];
    const uint8_t* data = heif_image_get_plane_readonly2(image, channel, &stride);
    require(data && stride >= (size_t)width &&
            heif_image_get_width(image, channel) == width &&
            heif_image_get_height(image, channel) == height &&
            heif_image_get_bits_per_pixel(image, channel) == 8, "bad native plane");
    for (int y = 0; y < height; ++y) write_bytes(data + y*stride, width);
  }
  heif_image_release(image);
}

static void thumbnails(heif_image_handle* handle, int expected, int lossless) {
  const int count = heif_image_handle_get_number_of_thumbnails(handle);
  require(count == expected, "unexpected thumbnail count");
  number(count);
  heif_item_id ids[2];
  require(heif_image_handle_get_list_of_thumbnail_IDs(handle, ids, 2) == count,
          "unexpected thumbnail ID count");
  for (int j = 0; j < count; ++j) {
    heif_image_handle* thumb = NULL;
    check(heif_image_handle_get_thumbnail(handle, ids[j], &thumb));
    pixels(thumb, ids[j], lossless);
    heif_image_handle_release(thumb);
  }
}

static void collection(heif_context* ctx, enum fixture kind, int lossless) {
  const int total = top_count(kind);
  heif_item_id primary, ids[1000];
  check(heif_context_get_primary_image_ID(ctx, &primary));
  require(heif_context_get_number_of_top_level_images(ctx) == total &&
          heif_context_get_list_of_top_level_image_IDs(ctx, ids, total) == total &&
          ids[primary_index(kind)] == primary, "unexpected top-level IDs or primary");
  // Big-endian u32 fields, length-prefixed container, then each top-level
  // image (id, w, h, tight RGB8, native planes), thumbnail count and thumbnails.
  number(primary);
  for (int i = 0; i < total; ++i) {
    heif_image_handle* handle = NULL;
    check(heif_context_get_image_handle(ctx, ids[i], &handle));
    require(!!heif_image_handle_is_primary_image(handle) == (ids[i] == primary), "primary flag");
    if (kind == INVENTORY) {
      // Check all IDs and dimensions, but only decode the selected picture.
      require(ids[i] == (heif_item_id)(i+1) && heif_image_handle_get_item_id(handle) == ids[i] &&
              heif_image_handle_get_width(handle) == 64 && heif_image_handle_get_height(handle) == 64,
              "unexpected inventory ID or size");
      if (ids[i] == primary) pixels(handle, primary, lossless);
      heif_image_handle_release(handle);
      continue;
    }
    pixels(handle, ids[i], lossless);
    int expected = (with_thumbnail(kind) || kind == REBOUND) && i == 0;
    if (kind == TWO_THUMBS && i == 1) expected = 2;
    thumbnails(handle, expected, lossless);
    heif_image_handle_release(handle);
  }
}

static void rgba_pixels(heif_image_handle* handle, heif_chroma layout) {
  const int wide = layout != heif_chroma_interleaved_RGBA;
  const int step = wide ? 8 : 4;
  heif_image* image = NULL;
  check(heif_decode_image(handle, &image, heif_colorspace_RGB, layout, NULL));
  int w = heif_image_get_primary_width(image), h = heif_image_get_primary_height(image);
  size_t stride;
  const uint8_t* data = heif_image_get_plane_readonly2(image, heif_channel_interleaved, &stride);
  require(data && w == RGBA_WIDTH && h == RGBA_HEIGHT && stride >= (size_t)w * step &&
          heif_image_get_chroma_format(image) == layout &&
          heif_image_get_bits_per_pixel_range(image, heif_channel_interleaved) == (wide ? 10 : 8),
          "bad RGBA output");
  if (!wide) {
    number(w);
    number(h);
    number(!!heif_image_handle_is_premultiplied_alpha(handle));
  }
  for (int y = 0; y < h; ++y) write_bytes(data + y*stride, (size_t)w * step);
  heif_image_release(image);
}

static void rgba(heif_context* ctx, int premultiplied) {
  heif_image_handle* handle = NULL;
  check(heif_context_get_primary_image_handle(ctx, &handle));
  require(heif_image_handle_has_alpha_channel(handle), "no alpha channel");
  require(!!heif_image_handle_is_premultiplied_alpha(handle) == premultiplied,
          "unexpected premultiplied flag");
  rgba_pixels(handle, heif_chroma_interleaved_RGBA);
  heif_image_handle_release(handle);
}

// Borrow the native monochrome plane and emit tightly packed little-endian samples.
static void auxiliary_pixels(heif_image_handle* master, heif_item_id id) {
  heif_image_handle* child = NULL;
  check(heif_image_handle_get_auxiliary_image_handle(master, id, &child));
  require(heif_image_handle_get_item_id(child) == id, "wrong auxiliary handle");
  const char* type = NULL;
  check(heif_image_handle_get_auxiliary_type(child, &type));
  require(type && strlen(type) < 256, "missing or unexpected auxiliary type");
  number((uint32_t)strlen(type));
  write_bytes(type, strlen(type));
  heif_image_handle_release_auxiliary_type(child, &type);

  heif_image* image = NULL;
  check(heif_decode_image(child, &image, heif_colorspace_undefined, heif_chroma_undefined, NULL));
  int w = heif_image_get_width(image, heif_channel_Y), h = heif_image_get_height(image, heif_channel_Y);
  int bits = heif_image_get_bits_per_pixel_range(image, heif_channel_Y);
  size_t stride;
  const uint8_t* data = heif_image_get_plane_readonly2(image, heif_channel_Y, &stride);
  require(heif_image_get_colorspace(image) == heif_colorspace_monochrome &&
          data && w > 0 && w <= RGBA_WIDTH && h > 0 && h <= RGBA_HEIGHT &&
          (bits == 8 || bits == 10) && stride >= (size_t)w * (bits == 8 ? 1 : 2),
          "unexpected auxiliary layout");
  number(w);
  number(h);
  number(bits);
  for (int y = 0; y < h; ++y) {
    const uint8_t* native = data + y * stride;
    if (bits == 8) write_bytes(native, w);
    else {
      uint8_t row[RGBA_WIDTH * 2];
      for (int x = 0; x < w; ++x) {
        uint16_t sample;
        memcpy(&sample, native + x * 2, 2);
        row[x * 2] = (uint8_t)sample;
        row[x * 2 + 1] = (uint8_t)(sample >> 8);
      }
      write_bytes(row, (size_t)w * 2);
    }
  }
  heif_image_release(image);
  heif_image_handle_release(child);
}

static void auxiliaries(heif_context* ctx) {
  heif_item_id primary, top[2];
  check(heif_context_get_primary_image_ID(ctx, &primary));
  require(heif_context_get_number_of_top_level_images(ctx) == 2 &&
          heif_context_get_list_of_top_level_image_IDs(ctx, top, 2) == 2,
          "unexpected top-level images");
  number(primary);
  for (int i = 0; i < 2; ++i) {
    heif_image_handle* handle = NULL;
    check(heif_context_get_image_handle(ctx, top[i], &handle));
    number(top[i]);
    number(!!heif_image_handle_has_alpha_channel(handle));
    rgba_pixels(handle, heif_chroma_interleaved_RGBA);
    rgba_pixels(handle, heif_chroma_interleaved_RRGGBBAA_LE);
    rgba_pixels(handle, heif_chroma_interleaved_RRGGBBAA_BE);
    thumbnails(handle, i == 1, 1);
    heif_item_id depth = 0;
    int has_depth = !!heif_image_handle_has_depth_image(handle);
    require(heif_image_handle_get_number_of_depth_images(handle) == has_depth &&
            heif_image_handle_get_list_of_depth_image_IDs(handle, &depth, 1) == has_depth,
            "inconsistent depth image count");
    if (has_depth) {
      heif_image_handle* child = NULL;
      check(heif_image_handle_get_depth_image_handle(handle, depth, &child));
      require(heif_image_handle_get_item_id(child) == depth, "wrong depth handle");
      heif_image_handle_release(child);
    }
    number(depth);
    const int alpha = LIBHEIF_AUX_IMAGE_FILTER_OMIT_ALPHA, z = LIBHEIF_AUX_IMAGE_FILTER_OMIT_DEPTH;
    const int filters[] = {0, alpha, z, alpha | z};
    for (int j = 0; j < 4; ++j) {
      heif_item_id ids[2];
      int count = heif_image_handle_get_number_of_auxiliary_images(handle, filters[j]);
      require(heif_image_handle_get_list_of_auxiliary_image_IDs(handle, filters[j], ids, 2) == count,
              "unexpected auxiliary ID count");
      number(count);
      for (int k = 0; k < count; ++k) {
        number(ids[k]);
        if (!filters[j]) auxiliary_pixels(handle, ids[k]);
      }
    }
    heif_image_handle_release(handle);
  }
}

int main(int argc, char** argv) {
  if (argc != 3 || (strcmp(argv[1], "heic") && strcmp(argv[1], "avif")) ||
      strcmp(heif_get_version(), "1.23.7")) return 2;
  enum fixture kind;
  const int read_back = !strncmp(argv[2], "read-", 5);
  const char* mode = argv[2] + (read_back ? 5 : 0);
  int lossless = 0;
  if (!strcmp(mode, "collection")) kind = COLLECTION;
  else if (!strcmp(mode, "pair")) kind = PAIR;
  else if (!strcmp(mode, "thumb")) kind = THUMB;
  else if (!strcmp(mode, "three")) kind = THREE;
  else if (!strcmp(mode, "five")) kind = FIVE;
  else if (!strcmp(mode, "three-lossless")) { kind = THREE; lossless = 1; }
  else if (!strcmp(mode, "five-lossless")) { kind = FIVE; lossless = 1; }
  else if (!strcmp(mode, "two-thumbs")) kind = TWO_THUMBS;
  else if (!strcmp(mode, "two-thumbs-lossless")) { kind = TWO_THUMBS; lossless = 1; }
  else if (!strcmp(mode, "rebound")) kind = REBOUND;
  else if (!strcmp(mode, "rebound-lossless")) { kind = REBOUND; lossless = 1; }
  else if (read_back && !strcmp(mode, "inventory")) { kind = INVENTORY; lossless = 1; }
  else if (read_back && !strcmp(mode, "auxiliaries")) kind = AUXILIARIES;
  else if (!strcmp(mode, "switched")) kind = SWITCHED;
  else if (!strcmp(mode, "straight")) kind = STRAIGHT;
  else if (!strcmp(mode, "premultiplied")) kind = PREMULTIPLIED;
  else if (!strcmp(mode, "straight-lossless")) { kind = STRAIGHT; lossless = 1; }
  else if (!strcmp(mode, "premultiplied-lossless")) { kind = PREMULTIPLIED; lossless = 1; }
  else return 2;
  check(heif_init(NULL));
  if (kind == SWITCHED || read_back) {
    length = fread(container, 1, sizeof(container), stdin);
    require(length && feof(stdin) && !ferror(stdin), "bad rewritten container");
  } else {
    encode(!strcmp(argv[1], "heic"), kind, lossless);
  }
  heif_context* ctx = heif_context_alloc();
  require(ctx != NULL, "cannot allocate decoder context");
  check(heif_context_read_from_memory_without_copy(ctx, container, length, NULL));
  number((uint32_t)length);
  write_bytes(container, length);
  if (kind == AUXILIARIES) auxiliaries(ctx);
  else if (kind != STRAIGHT && kind != PREMULTIPLIED) collection(ctx, kind, lossless);
  else {
    rgba(ctx, kind == PREMULTIPLIED);
    if (!read_back) write_bytes(source_rgba, sizeof(source_rgba));
  }
  heif_context_free(ctx);
  heif_deinit();
  return fflush(stdout) == 0 ? 0 : 1;
}
