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

// Keep the generated container in a bounded in-memory writer. The uncompressed
// inputs, including the thumbnail, together occupy less than 160 KiB.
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

enum fixture { COLLECTION, SWITCHED, PAIR, THUMB, STRAIGHT, PREMULTIPLIED };
enum { RGBA_WIDTH = 129, RGBA_HEIGHT = 97 };
static uint8_t source_rgba[RGBA_WIDTH * RGBA_HEIGHT * 4];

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
  if (kind == COLLECTION || kind == PAIR || kind == THUMB) {
    heif_image* first = pattern(ctx, 192, 144, 0, kind);
    heif_image* second = pattern(ctx, 129, 97, 1, kind);
    heif_image_handle *a = NULL, *b = NULL, *thumb = NULL;
    check(heif_context_encode_image(ctx, first, encoder, NULL, &a));
    // Insert a thumbnail between the two images to exercise noncontiguous IDs.
    if (kind != PAIR) {
      check(heif_context_encode_thumbnail(ctx, first, a, encoder, NULL, 97, &thumb));
      require(thumb != NULL, "missing thumbnail");
      heif_image_handle_release(thumb);
    }
    if (kind != THUMB) {
      check(heif_context_encode_image(ctx, second, encoder, NULL, &b));
      check(heif_context_set_primary_image(ctx, b));
      heif_image_handle_release(b);
    }
    heif_image_handle_release(a);
    heif_image_release(second);
    heif_image_release(first);
  } else {
    heif_image* image = pattern(ctx, RGBA_WIDTH, RGBA_HEIGHT, 1, kind);
    if (lossless) {
      heif_encoding_options* options = heif_encoding_options_alloc();
      heif_color_profile_nclx* profile = heif_nclx_color_profile_alloc();
      require(options && profile, "missing encoding options");
      check(heif_nclx_color_profile_set_color_primaries(profile, 1));
      check(heif_nclx_color_profile_set_transfer_characteristics(profile, 13));
      check(heif_nclx_color_profile_set_matrix_coefficients(profile, 0));
      profile->full_range_flag = 1;
      options->output_nclx_profile = profile;
      options->macOS_compatibility_workaround_no_nclx_profile = 0;
      check(heif_context_encode_image(ctx, image, encoder, options, NULL));
      heif_nclx_color_profile_free(profile);
      heif_encoding_options_free(options);
    } else {
      check(heif_context_encode_image(ctx, image, encoder, NULL, NULL));
    }
    heif_image_release(image);
  }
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

static void pixels(heif_image_handle* handle, heif_item_id id) {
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
          heif_image_get_chroma_format(image) == heif_chroma_420, "expected native YUV420");
  const heif_channel channels[] = {heif_channel_Y, heif_channel_Cb, heif_channel_Cr};
  for (int i = 0; i < 3; ++i) {
    int width = i ? (w+1)/2 : w, height = i ? (h+1)/2 : h;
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

static void collection(heif_context* ctx, enum fixture kind) {
  int total = kind == THUMB ? 1 : 2;
  int first = kind == SWITCHED || kind == THUMB;
  heif_item_id primary, ids[2];
  check(heif_context_get_primary_image_ID(ctx, &primary));
  require(heif_context_get_number_of_top_level_images(ctx) == total &&
          heif_context_get_list_of_top_level_image_IDs(ctx, ids, 2) == total &&
          ids[first ? 0 : 1] == primary, "unexpected top-level IDs or primary");
  // Big-endian u32 fields, length-prefixed container, then each top-level
  // image (id, w, h, tight RGB8, I420) followed by its thumbnail count and images.
  number(primary);
  for (int i = 0; i < total; ++i) {
    heif_image_handle* handle = NULL;
    check(heif_context_get_image_handle(ctx, ids[i], &handle));
    require(!!heif_image_handle_is_primary_image(handle) == (ids[i] == primary), "primary flag");
    pixels(handle, ids[i]);
    int count = heif_image_handle_get_number_of_thumbnails(handle);
    require(count == (kind != PAIR && i == 0), "unexpected thumbnail count");
    number(count);
    if (count) {
      heif_item_id id;
      require(heif_image_handle_get_list_of_thumbnail_IDs(handle, &id, 1) == 1, "no thumbnail ID");
      heif_image_handle* thumb = NULL;
      check(heif_image_handle_get_thumbnail(handle, id, &thumb));
      pixels(thumb, id);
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
  int read_back = 0, lossless = 0;
  if (!strcmp(argv[2], "collection")) kind = COLLECTION;
  else if (!strcmp(argv[2], "pair")) kind = PAIR;
  else if (!strcmp(argv[2], "thumb")) kind = THUMB;
  else if (!strcmp(argv[2], "read-pair")) { kind = PAIR; read_back = 1; }
  else if (!strcmp(argv[2], "read-thumb")) { kind = THUMB; read_back = 1; }
  else if (!strcmp(argv[2], "switched")) kind = SWITCHED;
  else if (!strcmp(argv[2], "straight")) kind = STRAIGHT;
  else if (!strcmp(argv[2], "premultiplied")) kind = PREMULTIPLIED;
  else if (!strcmp(argv[2], "straight-lossless")) { kind = STRAIGHT; lossless = 1; }
  else if (!strcmp(argv[2], "premultiplied-lossless")) { kind = PREMULTIPLIED; lossless = 1; }
  else if (!strcmp(argv[2], "read-straight")) { kind = STRAIGHT; read_back = 1; }
  else if (!strcmp(argv[2], "read-premultiplied")) { kind = PREMULTIPLIED; read_back = 1; }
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
  if (kind != STRAIGHT && kind != PREMULTIPLIED) collection(ctx, kind);
  else {
    rgba(ctx, kind == PREMULTIPLIED);
    if (!read_back) write_bytes(source_rgba, sizeof(source_rgba));
  }
  heif_context_free(ctx);
  heif_deinit();
  return fflush(stdout) == 0 ? 0 : 1;
}
