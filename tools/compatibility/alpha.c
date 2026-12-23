// SPDX-License-Identifier: LGPL-3.0-or-later
// Native planes with optional alpha or interleaved RGB8, little-endian samples.
// Rust and libheif each encode and decode the same data in separate processes.
#include <libheif/heif.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#ifndef WIDTH
#define WIDTH 65
#endif
#ifndef HEIGHT
#define HEIGHT 67
#endif
static const heif_channel channels[] = {
  heif_channel_Y, heif_channel_Cb, heif_channel_Cr, heif_channel_Alpha
};
enum fixture { STRAIGHT, PREMULTIPLIED, COLLECTION };
enum { MAX_IMAGES = 4 };
struct item {
  heif_chroma layout;
  int depth, rgb;
};
struct request {
  enum fixture kind;
  int count, primary;
  struct item items[MAX_IMAGES];
};
static uint8_t container[1 << 20];
static size_t length;

static void require(int ok, const char* message) {
  if (!ok) {
    fprintf(stderr, "%s\n", message);
    exit(1);
  }
}

static void check(heif_error err) {
  require(err.code == heif_error_Ok, err.message);
}

static heif_error append(heif_context* ctx, const void* data, size_t size, void* user) {
  (void)ctx;
  (void)user;
  require(size <= sizeof(container) - length, "oversized fixture");
  if (size) memcpy(container + length, data, size);
  length += size;
  return (heif_error){heif_error_Ok, heif_suberror_Unspecified, NULL};
}

static void write_bytes(const void* p, size_t n) {
  require(fwrite(p, 1, n, stdout) == n, "write failed");
}

static heif_colorspace space(heif_chroma layout) {
  return layout == heif_chroma_planar ? heif_colorspace_monochrome : heif_colorspace_YCbCr;
}

static void planes(heif_context* ctx, heif_image* image, heif_chroma layout, int depth,
                   int input, int alpha) {
  for (size_t i = 0; i < (alpha ? 4u : 3u); ++i) {
    const int uv = (i == 1 || i == 2);
    if (uv && layout == heif_chroma_planar) continue;
    const heif_channel channel = channels[i];
    const int w = uv && layout != heif_chroma_444 ? (WIDTH + 1) / 2 : WIDTH;
    const int h = uv && layout == heif_chroma_420 ? (HEIGHT + 1) / 2 : HEIGHT;
    if (input) check(heif_image_add_plane_safe(image, channel, w, h, depth,
                                              heif_context_get_security_limits(ctx)));
    size_t stride = 0;
    uint8_t* data = heif_image_get_plane2(image, channel, &stride);
    const size_t row_size = (size_t)w * (depth == 8 ? 1 : 2);
    require(data && stride >= row_size && heif_image_get_width(image, channel) == w &&
            heif_image_get_height(image, channel) == h &&
            heif_image_get_bits_per_pixel_range(image, channel) == depth &&
            heif_image_get_bits_per_pixel(image, channel) == (depth == 8 ? 8 : 16),
            "unexpected native plane");
    for (int y = 0; y < h; ++y) {
      uint8_t row[WIDTH * 2];
      uint8_t* native = data + y * stride;
      if (input) require(fread(row, 1, row_size, stdin) == row_size, "short plane");
      if (depth == 8) {
        if (input) memcpy(native, row, row_size);
        else write_bytes(native, row_size);
        continue;
      }
      for (int x = 0; x < w; ++x) {
        uint16_t sample;
        if (input) {
          sample = (uint16_t)(row[2*x] | row[2*x + 1] << 8);
          memcpy(native + 2*x, &sample, 2);
        } else {
          memcpy(&sample, native + 2*x, 2);
          row[2*x] = (uint8_t)sample;
          row[2*x + 1] = (uint8_t)(sample >> 8);
        }
      }
      if (!input) write_bytes(row, row_size);
    }
  }
}

static void encode(heif_context* ctx, int hevc, const struct request* req, const char* mode) {
  heif_encoder* enc = NULL;
  check(heif_context_get_encoder_for_format(ctx,
        hevc ? heif_compression_HEVC : heif_compression_AV1, &enc));
  const int lossless = !strcmp(mode, "lossless");
  if (lossless) check(heif_encoder_set_lossless(enc, 1));
  else check(heif_encoder_set_lossy_quality(enc, !strcmp(mode, "q42") ? 42 : 80));
  if (hevc) {
    check(heif_encoder_set_parameter_string(enc, "preset", "medium"));
    check(heif_encoder_set_parameter_string(enc, "x265:pools", "none"));
    check(heif_encoder_set_parameter_string(enc, "x265:frame-threads", "1"));
  } else {
    check(heif_encoder_set_parameter_integer(enc, "threads", 1));
    check(heif_encoder_set_parameter_integer(enc, "speed", 6));
    if (lossless) check(heif_encoder_set_parameter_string(enc, "tune", "ssim"));
    if (!strcmp(mode, "alpha42")) check(heif_encoder_set_parameter_integer(enc, "alpha-quality", 42));
    if (!strcmp(mode, "alpha-lossless")) check(heif_encoder_set_parameter_boolean(enc, "lossless-alpha", 1));
  }
  heif_encoding_options* options = heif_encoding_options_alloc();
  heif_color_profile_nclx* profile = heif_nclx_color_profile_alloc();
  require(options && profile, "missing encoding options");
  check(heif_nclx_color_profile_set_color_primaries(profile, 1));
  check(heif_nclx_color_profile_set_transfer_characteristics(profile, 13));
  profile->full_range_flag = 1;
  options->output_nclx_profile = profile;
  options->macOS_compatibility_workaround_no_nclx_profile = 0;
  for (int i = 0; i < req->count; ++i) {
    const struct item item = req->items[i];
    const heif_chroma layout = item.layout;
    check(heif_encoder_set_parameter_string(enc, "chroma",
          layout == heif_chroma_444 ? "444" : layout == heif_chroma_422 ? "422" : "420"));
    check(heif_nclx_color_profile_set_matrix_coefficients(profile, item.rgb && lossless ? 0 : 6));
    heif_image* image = NULL;
    if (item.rgb) {
      check(heif_image_create(WIDTH, HEIGHT, heif_colorspace_RGB, heif_chroma_interleaved_RGB, &image));
      check(heif_image_add_plane_safe(image, heif_channel_interleaved, WIDTH, HEIGHT, 8,
                                     heif_context_get_security_limits(ctx)));
      size_t stride;
      uint8_t* data = heif_image_get_plane2(image, heif_channel_interleaved, &stride);
      require(data && stride >= WIDTH * 3, "bad RGB8 input plane");
      for (int y = 0; y < HEIGHT; ++y) {
        require(fread(data + y * stride, 3, WIDTH, stdin) == WIDTH, "short RGB8 input");
      }
    } else {
      check(heif_image_create(WIDTH, HEIGHT, space(layout), layout, &image));
      planes(ctx, image, layout, item.depth, 1, req->kind != COLLECTION);
      heif_image_set_premultiplied_alpha(image, req->kind == PREMULTIPLIED);
      check(heif_image_set_nclx_color_profile(image, profile));
    }
    heif_image_handle* handle = NULL;
    // RGB8 Q80 keeps colour signalling in the bitstream only.
    check(heif_context_encode_image(ctx, image, enc, item.rgb && !lossless ? NULL : options, &handle));
    if (i && i + 1 == req->primary) check(heif_context_set_primary_image(ctx, handle));
    heif_image_handle_release(handle);
    heif_image_release(image);
  }
  require(fgetc(stdin) == EOF && !ferror(stdin), "trailing input samples");
  heif_writer writer = {1, append};
  check(heif_context_write(ctx, &writer, NULL));
  write_bytes(container, length);
  heif_nclx_color_profile_free(profile);
  heif_encoding_options_free(options);
  heif_encoder_release(enc);
}

static void decode_item(heif_context* ctx, heif_image_handle* handle, heif_decoding_options* options,
                        struct item item, enum fixture kind) {
  const heif_chroma layout = item.layout;
  const int depth = item.depth;
  require(!!heif_image_handle_has_alpha_channel(handle) == (kind != COLLECTION) &&
          !!heif_image_handle_is_premultiplied_alpha(handle) == (kind == PREMULTIPLIED),
          "bad alpha flags");
  heif_image* image = NULL;
  check(heif_decode_image(handle, &image, heif_colorspace_undefined, heif_chroma_undefined, options));
  require(heif_image_get_colorspace(image) == space(layout) &&
          heif_image_get_chroma_format(image) == layout, "unexpected native chroma");
  heif_color_profile_nclx* profile = NULL;
  check(heif_image_get_nclx_color_profile(image, &profile));
  require(profile->color_primaries == 1 && profile->transfer_characteristics == 13 &&
          profile->matrix_coefficients == (item.rgb && layout == heif_chroma_444 ? 0 : 6) &&
          profile->full_range_flag, "unexpected NCLX");
  heif_nclx_color_profile_free(profile);
  planes(ctx, image, layout, depth, 0, kind != COLLECTION);
  heif_image_release(image);
  if (kind == COLLECTION) return;

  options->output_image_nclx_profile_passthrough = 0;
  const heif_chroma wide[] = {
    heif_chroma_interleaved_RRGGBBAA_LE, heif_chroma_interleaved_RRGGBBAA_BE
  };
  for (int i = 0; i < 2; ++i) {
    check(heif_decode_image(handle, &image, heif_colorspace_RGB, wide[i], options));
    const heif_channel c = heif_channel_interleaved;
    size_t stride = 0;
    const uint8_t* data = heif_image_get_plane_readonly2(image, c, &stride);
    require(data && stride >= WIDTH * 8 && heif_image_get_width(image, c) == WIDTH &&
            heif_image_get_height(image, c) == HEIGHT &&
            heif_image_get_chroma_format(image) == wide[i] &&
            heif_image_get_bits_per_pixel(image, c) == 64 &&
            heif_image_get_bits_per_pixel_range(image, c) == (depth == 8 ? 10 : depth),
            "unexpected wide RGBA layout");
    for (int y = 0; y < HEIGHT; ++y) write_bytes(data + y*stride, WIDTH * 8);
    heif_image_release(image);
  }
}

static void decode(heif_context* ctx, const struct request* req) {
  length = fread(container, 1, sizeof(container), stdin);
  require(length && feof(stdin) && !ferror(stdin), "bad encoded input");
  check(heif_context_read_from_memory_without_copy(ctx, container, length, NULL));
  heif_decoding_options* options = heif_decoding_options_alloc();
  require(options != NULL, "missing decoding options");
  options->num_codec_threads = 1;
  options->strict_decoding = 1;
  options->output_image_nclx_profile_passthrough = 1;
  heif_item_id ids[MAX_IMAGES], primary;
  check(heif_context_get_primary_image_ID(ctx, &primary));
  require(primary == (heif_item_id)req->primary &&
          heif_context_get_number_of_top_level_images(ctx) == req->count &&
          heif_context_get_list_of_top_level_image_IDs(ctx, ids, req->count) == req->count,
          "unexpected top-level image count or primary");
  for (int i = 0; i < req->count; ++i) {
    heif_image_handle* handle = NULL;
    if (req->kind == COLLECTION) check(heif_context_get_image_handle(ctx, ids[i], &handle));
    else check(heif_context_get_primary_image_handle(ctx, &handle));
    require(ids[i] == (heif_item_id)(i + 1) && heif_image_handle_get_item_id(handle) == ids[i] &&
            !!heif_image_handle_is_primary_image(handle) == (ids[i] == primary), "unexpected item ID");
    decode_item(ctx, handle, options, req->items[i], req->kind);
    heif_image_handle_release(handle);
  }
  heif_decoding_options_free(options);
}

int main(int argc, char** argv) {
  // Container, fixture, mode, primary ID, then one (layout, depth or rgb) per image.
  if (argc < 7 || argc > 5 + MAX_IMAGES * 2 || (argc - 5) % 2 ||
      (strcmp(argv[1], "heic") && strcmp(argv[1], "avif")) ||
      strcmp(heif_get_version(), "1.23.7")) return 2;
  struct request req = {.count = (argc - 5) / 2, .primary = argv[4][0] - '0'};
  if (req.primary < 1 || req.primary > req.count || argv[4][1]) return 2;
  if (!strcmp(argv[2], "straight")) req.kind = STRAIGHT;
  else if (!strcmp(argv[2], "prem")) req.kind = PREMULTIPLIED;
  else if (!strcmp(argv[2], "collection")) req.kind = COLLECTION;
  else return 2;
  if (req.kind != COLLECTION && req.count != 1) return 2;
  for (int i = 0; i < req.count; ++i) {
    const char* layout = argv[5 + i * 2];
    const char* depth = argv[6 + i * 2];
    struct item* item = &req.items[i];
    if (!strcmp(layout, "400")) item->layout = heif_chroma_planar;
    else if (!strcmp(layout, "420")) item->layout = heif_chroma_420;
    else if (!strcmp(layout, "422")) item->layout = heif_chroma_422;
    else if (!strcmp(layout, "444")) item->layout = heif_chroma_444;
    else return 2;
    item->rgb = !strcmp(depth, "rgb") && req.kind == COLLECTION;
    item->depth = item->rgb || !strcmp(depth, "8") ? 8 :
                  !strcmp(depth, "10") ? 10 : !strcmp(depth, "12") ? 12 : 0;
    if (!item->depth) return 2;
  }
  const int hevc = !strcmp(argv[1], "heic");
  const char* mode = argv[3];
  check(heif_init(NULL));
  heif_context* ctx = heif_context_alloc();
  require(ctx != NULL, "missing context");
  if (!strcmp(mode, "lossless") || !strcmp(mode, "q80") || !strcmp(mode, "q42") ||
      (!hevc && (!strcmp(mode, "alpha-lossless") || !strcmp(mode, "alpha42")))) {
    encode(ctx, hevc, &req, mode);
  } else if (!strcmp(mode, "decode")) {
    decode(ctx, &req);
  } else return 2;
  heif_context_free(ctx);
  heif_deinit();
  return fflush(stdout) == 0 ? 0 : 1;
}
