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

enum fixture { COLLECTION, SWITCHED, PAIR, THUMB, THREE, FIVE, INVENTORY, STRAIGHT, PREMULTIPLIED };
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
  if (kind == THREE) return 3;
  return kind == PAIR || kind == COLLECTION || kind == SWITCHED ? 2 : 1;
}

static int primary_index(enum fixture kind) {
  if (kind == INVENTORY) return 998;
  if (kind == FIVE) return 3;
  return kind == PAIR || kind == COLLECTION || kind == THREE ? 1 : 0;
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
  for (int i = 0; i < top_count(kind); ++i) {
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
    heif_image_handle_release(handle);
    heif_image_release(image);
  }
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
    int count = heif_image_handle_get_number_of_thumbnails(handle);
    require(count == (with_thumbnail(kind) && i == 0), "unexpected thumbnail count");
    number(count);
    if (count) {
      heif_item_id id;
      require(heif_image_handle_get_list_of_thumbnail_IDs(handle, &id, 1) == 1, "no thumbnail ID");
      heif_image_handle* thumb = NULL;
      check(heif_image_handle_get_thumbnail(handle, id, &thumb));
      pixels(thumb, id, lossless);
      heif_image_handle_release(thumb);
    }
    heif_image_handle_release(handle);
  }
}

static void rgba(heif_context* ctx, int premultiplied) {
  heif_image_handle* handle = NULL;
  check(heif_context_get_primary_image_handle(ctx, &handle));
  require(heif_image_handle_has_alpha_channel(handle), "no alpha channel");
  int flag = !!heif_image_handle_is_premultiplied_alpha(handle);
  require(flag == premultiplied, "unexpected premultiplied flag");
  heif_image* image = NULL;
  check(heif_decode_image(handle, &image, heif_colorspace_RGB, heif_chroma_interleaved_RGBA, NULL));
  int w = heif_image_get_primary_width(image), h = heif_image_get_primary_height(image);
  size_t stride;
  const uint8_t* data = heif_image_get_plane_readonly2(image, heif_channel_interleaved, &stride);
  require(data && w == RGBA_WIDTH && h == RGBA_HEIGHT && stride >= (size_t)w * 4, "bad RGBA output");
  number(w);
  number(h);
  number(flag);
  for (int y = 0; y < h; ++y) write_bytes(data + y*stride, (size_t)w * 4);
  heif_image_release(image);
  heif_image_handle_release(handle);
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
  else if (read_back && !strcmp(mode, "inventory")) { kind = INVENTORY; lossless = 1; }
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
  if (kind != STRAIGHT && kind != PREMULTIPLIED) collection(ctx, kind, lossless);
  else {
    rgba(ctx, kind == PREMULTIPLIED);
    if (!read_back) write_bytes(source_rgba, sizeof(source_rgba));
  }
  heif_context_free(ctx);
  heif_deinit();
  return fflush(stdout) == 0 ? 0 : 1;
}
