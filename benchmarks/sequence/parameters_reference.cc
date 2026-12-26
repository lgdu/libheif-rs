// SPDX-License-Identifier: LGPL-3.0-or-later
// Public API only. Link each invocation against one of the isolated plugin builds.
#include <libheif/heif.h>
#include <libheif/heif_uncompressed.h>
#include <libheif/heif_tiling.h>
#include <cstring>
#include <iostream>
#include <memory>
#include <stdexcept>
#include <string>

namespace {
void check(heif_error e) {
  if (e.code) throw std::runtime_error(e.message);
}

std::string status(heif_error e) {
  if (!e.code) return "ok";
  if (e.subcode == heif_suberror_Unsupported_parameter) return "unsupported";
  if (e.subcode == heif_suberror_Invalid_parameter_value) return "invalid";
  return std::to_string(e.code) + "/" + std::to_string(e.subcode);
}

std::string get(heif_encoder* encoder, const char* name) {
  char buf[1024]{};
  auto err = heif_encoder_get_parameter(encoder, name, buf, sizeof buf);
  return err.code ? "!" + status(err) : buf;
}

auto create(heif_context* context, const char* id) {
  const heif_encoder_descriptor* d = nullptr;
  if (heif_get_encoder_descriptors(heif_compression_undefined, id, &d, 1) != 1 ||
      std::strcmp(id, heif_encoder_descriptor_get_id_name(d)) != 0)
    throw std::runtime_error(std::string("missing encoder ") + id);
  heif_encoder* encoder = nullptr;
  check(heif_context_get_encoder(context, d, &encoder));
  return std::unique_ptr<heif_encoder, decltype(&heif_encoder_release)>(encoder, heif_encoder_release);
}

void list(heif_encoder* e) {
  for (auto params = heif_encoder_list_parameters(e); params && *params; ++params) {
    auto* p = *params;
    auto* name = heif_encoder_parameter_get_name(p);
    auto type = heif_encoder_parameter_get_type(p);
    std::string kind = "boolean", lower, upper, choices;
    if (type == heif_encoder_parameter_type_integer) {
      kind = "integer";
      int lo = 0, hi = 0, min = 0, max = 0, count = 0;
      const int* values = nullptr;
      check(heif_encoder_parameter_get_valid_integer_values(p, &lo, &hi, &min, &max, &count, &values));
      if (lo) lower = std::to_string(min);
      if (hi) upper = std::to_string(max);
      for (int i = 0; i < count; ++i) choices += (i ? " " : "") + std::to_string(values[i]);
    } else if (type == heif_encoder_parameter_type_string) {
      kind = "string";
      const char* const* values = nullptr;
      check(heif_encoder_parameter_get_valid_string_values(p, &values));
      for (int i = 0; values && values[i]; ++i) {
        if (i) choices += " ";
        choices += values[i];
      }
    }
    std::cout << name << '\t' << kind << '\t' << heif_encoder_has_default(e, name) << '\t'
              << get(e, name) << '\t' << lower << '\t' << upper << '\t' << choices << '\n';
  }
}

void unci() {
  auto alloc = [] {
    return std::unique_ptr<heif_unci_image_parameters, decltype(&heif_unci_image_parameters_release)>(
        heif_unci_image_parameters_alloc(), heif_unci_image_parameters_release);
  };
  auto show = [](const heif_unci_image_parameters& x) {
    std::cout << x.version << '\t' << x.image_width << '\t' << x.image_height << '\t'
              << x.tile_width << '\t' << x.tile_height << '\t' << int(x.compression) << '\n';
  };
  show(*alloc());
  for (int src : {0, 1, 2}) {
    for (int dst : {0, 1, 2}) {
      auto a = alloc(), b = alloc();
      *a = {src, 96, 48, 32, 24, heif_unci_compression_zlib};
      *b = {dst, 4, 4, 2, 2, heif_unci_compression_deflate};
      heif_unci_image_parameters_copy(b.get(), a.get());
      show(*b);
    }
  }

  const auto options = [] {
    return std::unique_ptr<heif_encoding_options, decltype(&heif_encoding_options_free)>(
        heif_encoding_options_alloc(), heif_encoding_options_free);
  };
  auto opt = options();
  std::cout << int(opt->version) << '\t' << int(opt->prefer_uncC_short_form) << '\t'
            << bool(opt->unci_parameters) << '\n';
  auto params = alloc();
  for (int src : {6, 7, 8, 9}) {
    for (int dst : {6, 7, 8, 9}) {
      auto a = options(), b = options();
      a->version = src;
      b->version = dst;
      a->prefer_uncC_short_form = 0;
      a->unci_parameters = params.get();
      heif_encoding_options_copy(b.get(), a.get());
      std::cout << int(b->version) << '\t' << int(b->prefer_uncC_short_form) << '\t'
                << (b->unci_parameters == params.get()) << '\n';
    }
  }
}

void items() {
  heif_image* raw = nullptr;
  check(heif_image_create(16, 8, heif_colorspace_RGB, heif_chroma_interleaved_RGB, &raw));
  auto img = std::unique_ptr<heif_image, decltype(&heif_image_release)>(raw, heif_image_release);
  check(heif_image_add_plane(raw, heif_channel_interleaved, 16, 8, 8));
  int stride = 0;
  auto pixels = heif_image_get_plane(raw, heif_channel_interleaved, &stride);
  for (int y = 0; y < 8; ++y)
    for (int i = 0; i < 48; ++i) pixels[y * stride + i] = (y * 51 + i * 19) % 256;
  // 0 whole image, 1 nested parameters, 2 direct overrides nested, 3 absent,
  // 4 non-integral tiling, 5 direct without options.
  std::string file;
  int mode, version, prefer, compression;
  while (std::cin >> file >> mode >> version >> prefer >> compression) {
    auto ctx = std::unique_ptr<heif_context, decltype(&heif_context_free)>(
        heif_context_alloc(), heif_context_free);
    auto enc = create(ctx.get(), "uncompressed");
    // A failed named override must not change the subsequent item or tile layout.
    if (status(heif_encoder_set_parameter(enc.get(), "interleave", "planar")) != "unsupported")
      throw std::runtime_error("unexpected interleave result");
    auto options = std::unique_ptr<heif_encoding_options, decltype(&heif_encoding_options_free)>(
        heif_encoding_options_alloc(), heif_encoding_options_free);
    auto method = static_cast<heif_unci_compression>(compression);
    heif_unci_image_parameters direct{1, 32, 16, 16, 8, method};
    auto nested = direct;
    if (mode == 2) nested = {1, 48, 8, 16, 8, heif_unci_compression_off};
    if (mode == 4) nested.image_width = 31;
    options->version = version;
    options->prefer_uncC_short_form = prefer;
    options->unci_parameters = mode == 3 ? nullptr : &nested;
    heif_image_handle* handle = nullptr;
    heif_error result;
    if (mode == 0) {
      result = heif_context_encode_image(ctx.get(), raw, enc.get(), options.get(), &handle);
    } else {
      result = heif_context_add_empty_unci_image(
          ctx.get(), mode == 2 || mode == 5 ? &direct : nullptr,
          mode == 5 ? nullptr : options.get(), raw, &handle);
    }
    auto h = std::unique_ptr<heif_image_handle, decltype(&heif_image_handle_release)>(
        handle, heif_image_handle_release);
    if (!result.code) {
      if (mode) {
        for (int y = 0; y < 2; ++y)
          for (int x = 0; x < 2; ++x)
            check(heif_context_add_image_tile(ctx.get(), handle, x, y, raw, enc.get()));
      }
      check(heif_context_write_to_file(ctx.get(), (file + ".heif").c_str()));
    }
    std::cout << file << '\t' << status(result) << std::endl;
  }
}

void verify() {
  std::string filename;
  int w, h;
  while (std::cin >> filename >> w >> h) {
    auto ctx = std::unique_ptr<heif_context, decltype(&heif_context_free)>(
        heif_context_alloc(), heif_context_free);
    check(heif_context_read_from_file(ctx.get(), filename.c_str(), nullptr));
    heif_image_handle* handle = nullptr;
    check(heif_context_get_primary_image_handle(ctx.get(), &handle));
    auto img = std::unique_ptr<heif_image_handle, decltype(&heif_image_handle_release)>(
        handle, heif_image_handle_release);
    heif_image* decoded = nullptr;
    check(heif_decode_image(handle, &decoded, heif_colorspace_RGB,
                           heif_chroma_interleaved_RGB, nullptr));
    auto image = std::unique_ptr<heif_image, decltype(&heif_image_release)>(
        decoded, heif_image_release);
    int stride = 0;
    auto plane = heif_image_get_plane_readonly(decoded, heif_channel_interleaved, &stride);
    if (!plane || heif_image_get_width(decoded, heif_channel_interleaved) != w ||
        heif_image_get_height(decoded, heif_channel_interleaved) != h || stride < 3 * w)
      throw std::runtime_error("unexpected layout " + filename);
    for (int y = 0; y < h; ++y)
      for (int i = 0; i < 3 * w; ++i)
        if (plane[y * stride + i] != ((y % 8) * 51 + (i % 48) * 19) % 256)
          throw std::runtime_error("unexpected pixel " + filename);
    std::cout << filename << "\texact\n";
  }
}
}  // namespace

int main(int argc, char** argv) try {
  if (argc != 3 || std::strcmp(heif_get_version(), "1.23.7") != 0)
    throw std::runtime_error("expected libheif 1.23.7, encoder and mode");
  if (!std::strcmp(argv[2], "unci")) {
    unci();
    return 0;
  }
  if (!std::strcmp(argv[2], "items")) {
    items();
    return 0;
  }
  if (!std::strcmp(argv[2], "verify")) {
    verify();
    return 0;
  }
  auto ctx = std::unique_ptr<heif_context, decltype(&heif_context_free)>(
      heif_context_alloc(), heif_context_free);
  if (!std::strcmp(argv[2], "list")) {
    list(create(ctx.get(), argv[1]).get());
    return 0;
  }
  if (std::strcmp(argv[2], "replay")) throw std::runtime_error("unknown mode");
  std::string line;
  auto encoder = create(ctx.get(), argv[1]);
  if (!std::strcmp(argv[1], "uncompressed")) {
    const char* const* choices = nullptr;
    check(heif_encoder_parameter_string_valid_values(encoder.get(), "interleave", &choices));
    if (choices || status(heif_encoder_parameter_string_valid_values(
                       encoder.get(), "unknown-p11", &choices)) != "unsupported")
      throw std::runtime_error("unexpected interleave value list");
  }
  while (std::getline(std::cin, line)) {
    auto first = line.find('\t'), last = line.rfind('\t');
    if (first == std::string::npos || first == last) throw std::runtime_error("bad input");
    if (line[0] == '1') encoder = create(ctx.get(), argv[1]);
    auto name = line.substr(first + 1, last - first - 1);
    auto value = line.substr(last + 1);
    auto before = get(encoder.get(), name.c_str());
    auto result = heif_encoder_set_parameter(encoder.get(), name.c_str(), value.c_str());
    std::cout << heif_encoder_has_default(encoder.get(), name.c_str()) << '\t' << before << '\t'
              << status(result) << '\t' << get(encoder.get(), name.c_str()) << '\n';
  }
  return 0;
} catch (const std::exception& e) {
  std::cerr << e.what() << '\n';
  return 1;
}
