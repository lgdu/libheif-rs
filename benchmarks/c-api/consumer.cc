// SPDX-License-Identifier: LGPL-3.0-or-later
// Compile this client once with libheif's installed C++ wrapper. The wrapper
// has no gain-map class, so follow the underlying public C references too.
#include <libheif/heif_cxx.h>
#include <libheif/heif_items.h>
#include <libheif/heif_aux_images.h>
#include <cassert>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <dlfcn.h>
#include <iostream>
#include <memory>
#include <sstream>
#include <sys/stat.h>

class Reader final : public heif::Context::Reader {
  FILE* f;
  int64_t end;
public:
  explicit Reader(const char* path) : f(fopen(path, "rb")) {
    assert(f && !fseeko(f, 0, SEEK_END));
    end = ftello(f);
    rewind(f);
  }
  ~Reader() override { fclose(f); }
  int64_t get_position() const override { return ftello(f); }
  int read(void* out, size_t n) override { return fread(out, 1, n, f) != n; }
  int seek(int64_t pos) override { return fseeko(f, pos, SEEK_SET); }
  heif_reader_grow_status wait_for_file_size(int64_t size) override {
    return size <= end ? heif_reader_grow_status_size_reached : heif_reader_grow_status_size_beyond_eof;
  }
};

static uint64_t hash_bytes(const uint8_t* bytes, size_t size, uint64_t h = UINT64_C(14695981039346656037)) {
  for (size_t n = 0; n < size; n++) h = (h ^ bytes[n]) * UINT64_C(1099511628211);
  return h;
}

static void decode(std::ostream& out, heif::ImageHandle image) {
  try {
    const heif::Image pixels = image.decode_image(heif_colorspace_RGB, heif_chroma_interleaved_RGB);
    image = {};
    const auto channel = heif_channel_interleaved;
    int stride = 0, width = pixels.get_width(channel), height = pixels.get_height(channel);
    const auto* bytes = pixels.get_plane(channel, &stride);
    assert(width > 0 && height > 0 && bytes && stride >= width * 3);
    uint64_t hash = hash_bytes(nullptr, 0);
    for (int y = 0; y < height; ++y)
      hash = hash_bytes(bytes + size_t(y) * stride, size_t(width) * 3, hash);
    out << ' ' << width << 'x' << height << '/' << std::hex << hash << std::dec;
    const auto icc = pixels.get_raw_color_profile();
    out << " profile=" << pixels.get_color_profile_type() << '/' << icc.size() << '/'
        << std::hex << hash_bytes(icc.data(), icc.size()) << std::dec;
    try {
      const auto n = pixels.get_nclx_color_profile();
      out << '/' << n.get_color_primaries() << '/' << n.get_transfer_characteristics()
          << '/' << n.get_matrix_coefficients() << '/' << n.is_full_range();
    } catch (const heif::Error& e) {
      out << " nclx=" << e.get_code() << '/' << e.get_subcode();
    }
  } catch (const heif::Error& e) {
    out << " decode=" << e.get_code() << '/' << e.get_subcode();
  }
}

static void gains(std::ostream& out, heif::ImageHandle& image) {
  auto h = image.get_raw_image_handle();
  auto primary = heif_image_handle_get_item_id(h);
  using Context = std::unique_ptr<heif_context, decltype(&heif_context_free)>;
  Context ctx(heif_image_handle_get_context(h), &heif_context_free);
  assert(ctx);
  heif_item_id id = 0;
  assert(!heif_context_get_primary_image_ID(ctx.get(), &id).code && id == primary);
  std::vector<heif_item_id> ids(heif_context_get_number_of_items(ctx.get()));
  assert(heif_context_get_list_of_item_IDs(ctx.get(), ids.data(), ids.size()) == int(ids.size()));
  for (auto item : ids) {
    if (heif_item_get_item_type(ctx.get(), item) != heif_fourcc('t','m','a','p')) continue;
    for (int i = 0;; ++i) {
      uint32_t type = 0;
      heif_item_id* refs = nullptr;
      auto n = heif_context_get_item_references(ctx.get(), item, i, &type, &refs);
      if (!n) break;
      if (type == heif_fourcc('d','i','m','g') && n == 2 && refs[0] == primary) {
        out << " ISO=" << item << '/' << refs[0] << '/' << refs[1];
        heif_metadata_compression compression{};
        uint8_t* data = nullptr;
        size_t size = 0;
        auto err = heif_item_get_item_data(ctx.get(), item, &compression, &data, &size);
        out << " tmap=" << err.code << '/' << err.subcode << '/' << size;
        if (!err.code) {
          out << '/' << std::hex << hash_bytes(data, size) << std::dec;
          heif_release_item_data(ctx.get(), &data);
        }
        heif_image_handle* handle = nullptr;
        err = heif_context_get_image_handle(ctx.get(), refs[1], &handle);
        if (!err.code) decode(out, heif::ImageHandle(handle));
        else out << " handle=" << err.code << '/' << err.subcode;
      }
      heif_release_item_references(ctx.get(), &refs);
    }
  }
  ctx.reset();
  std::vector<heif_item_id> aux(heif_image_handle_get_number_of_auxiliary_images(h, 0));
  if (!aux.empty()) {
    assert(heif_image_handle_get_list_of_auxiliary_image_IDs(h, 0, aux.data(), aux.size()) == int(aux.size()));
    for (auto item : aux) {
      heif_image_handle* handle = nullptr;
      if (heif_image_handle_get_auxiliary_image_handle(h, item, &handle).code) continue;
      heif::ImageHandle child(handle);
      const char* type = nullptr;
      if (!heif_image_handle_get_auxiliary_type(handle, &type).code && type) {
        if (!strcmp(type, "urn:com:apple:photo:2020:aux:hdrgainmap")) {
          out << " Apple=" << item;
          decode(out, child);
        }
        heif_image_handle_release_auxiliary_type(handle, &type);
      }
    }
  }
}

int main(int argc, char** argv) {
  assert(argc == 3);
  Dl_info info;
  struct stat a{}, b{};
  assert(dladdr(reinterpret_cast<void*>(heif_image_handle_get_context), &info));
  assert(!stat(info.dli_fname, &a) && !stat(argv[1], &b) && a.st_dev == b.st_dev && a.st_ino == b.st_ino);
  assert(!heif_init(nullptr).code);
  std::ostringstream result, gain;
  Reader reader(argv[2]);
  try {
    heif::ImageHandle h;
    {
      heif::Context ctx;
      ctx.read_from_reader(reader);
      auto primary = ctx.get_primary_image_ID();
      h = ctx.get_primary_image_handle();
      assert(!h.empty() && h.is_primary_image());
      for (auto item : ctx.get_list_of_top_level_image_IDs()) {
        auto selected = ctx.get_image_handle(item);
        assert(ctx.is_top_level_image_ID(item));
        assert(selected.is_primary_image() == (item == primary));
        result << " id=" << item << '/' << selected.get_width() << 'x' << selected.get_height();
      }
    }
    // Drive the wrapper and its shared ownership after the Context is gone.
    gains(gain, h);
    for (auto t : h.get_list_of_thumbnail_IDs()) {
      result << " thumb=" << t;
      decode(result, h.get_thumbnail(t));
    }
    result << " Exif=" << h.get_list_of_metadata_block_IDs("Exif").size();
    for (auto m : h.get_list_of_metadata_block_IDs()) {
      auto bytes = h.get_metadata(m);
      auto tag = h.get_metadata_type(m) + "/" + h.get_metadata_content_type(m);
      result << " meta=" << m << '/' << bytes.size() << '/' << std::hex
             << hash_bytes(bytes.data(), bytes.size(),
                           hash_bytes(reinterpret_cast<const uint8_t*>(tag.data()), tag.size())) << std::dec;
    }
    result << " main";
    decode(result, std::move(h));
  } catch (const heif::Error& e) {
    result << " error=" << e.get_code() << '/' << e.get_subcode();
  }
  std::cout << "cpp," << result.str() << "\ngain," << (gain.str().empty() ? "none" : gain.str()) << '\n';
  heif_deinit();
}
