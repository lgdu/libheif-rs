// SPDX-License-Identifier: LGPL-3.0-or-later
// Compile this translation unit once with the released C++ header.
#include <libheif/heif_cxx.h>

#include <chrono>
#include <cstring>
#include <fstream>
#include <future>
#include <iostream>
#include <sstream>
#include <stdexcept>
#include <thread>
#include <vector>

namespace {
using namespace std::chrono_literals;
using Bytes = std::vector<uint8_t>;

Bytes load(const char *path) {
  std::ifstream input(path, std::ios::binary);
  Bytes bytes(std::istreambuf_iterator<char>(input), {});
  if (bytes.size() < 128) throw std::runtime_error("missing fixture");
  return bytes;
}

// Block the first callback until the producer green-lights the request.
// The reader and bytes outlive all handles including lazy payload reads.
struct Source final : heif::Context::Reader {
  const Bytes& bytes;
  std::string mode;
  std::promise<void> waiting, available;
  size_t pos = 0;
  unsigned callbacks = 0, injected = 0;
  bool paused;

  Source(const Bytes& b, const std::string& m, bool block = true)
      : bytes(b), mode(m), paused(block) {}

  bool enter(const char *op) {
    if (paused) {
      paused = false;
      waiting.set_value();
      if (available.get_future().wait_for(30s) != std::future_status::ready) return false;
    }
    if (++callbacks > 65536) return false;
    if (mode != op) return true;
    ++injected;
    return false;
  }
  int64_t get_position() const override { return int64_t(pos); }
  int read(void *out, size_t size) override {
    if (!enter("read") || size > bytes.size() - pos) return 1;
    if (mode == "partial" && size) {
      ++injected;
      std::memcpy(out, bytes.data() + pos, size / 2);
      pos += size / 2;
      return 1;
    }
    if (size) std::memcpy(out, bytes.data() + pos, size);
    pos += size;
    return 0;
  }
  int seek(int64_t offset) override {
    if (!enter("seek") || offset < 0 || uint64_t(offset) > bytes.size()) return 1;
    pos = size_t(offset);
    return 0;
  }
  heif_reader_grow_status wait_for_file_size(int64_t end) override {
    if (!enter("timeout")) return heif_reader_grow_status_timeout;
    if (mode == "eof" && end > 12) {
      ++injected;
      return heif_reader_grow_status_size_beyond_eof;
    }
    return end >= 0 && uint64_t(end) <= bytes.size()
        ? heif_reader_grow_status_size_reached : heif_reader_grow_status_size_beyond_eof;
  }
};

std::string pixels(const heif::Image& image) {
  int stride = 0;
  auto c = heif_channel_interleaved;
  int w = image.get_width(c), h = image.get_height(c);
  auto p = image.get_plane(c, &stride);
  if (!p || w <= 0 || h <= 0 || w > 4096 || h > 4096 || stride < w * 4)
    throw std::runtime_error("invalid plane");
  uint64_t hash = 14695981039346656037ULL;
  for (int y = 0; y < h; ++y)
    for (int x = 0; x < 4 * w; ++x) {
      hash ^= p[size_t(y) * stride + x];
      hash *= 1099511628211ULL;
    }
  std::ostringstream s;
  s << w << "x" << h << "-" << std::hex << hash;
  return s.str();
}

// Return the decoded image by value, long after the last reader/handle
// operation. Distinct shared_ptr copies can be dropped on separate threads.
heif::Image exercise(Source& src, Source& other, std::string& stage) {
  Source failed(src.bytes, "read", false);
  stage = "open";
  auto handle = [&]() {
    heif::Context context;
    if (src.mode == "recover") {
      try {
        context.read_from_reader(failed);
        throw std::runtime_error("failed callback unexpectedly accepted");
      } catch (const heif::Error& e) {
        if (!failed.injected || e.get_code() != heif_error_Invalid_input) throw;
      }
    }
    context.read_from_reader(src);
    stage = "primary";
    auto first = context.get_primary_image_handle();
    if (src.mode == "rebind") {
      stage = "rebind";
      context.read_from_reader(other);
      auto replacement = context.get_primary_image_handle();
      stage = "replacement";
      auto image = replacement.decode_image(heif_colorspace_RGB, heif_chroma_interleaved_RGBA);
      if (pixels(image).empty()) throw std::runtime_error("empty replacement");
    }
    return first;
  }();
  stage = "decode";
  auto image = handle.decode_image(heif_colorspace_RGB, heif_chroma_interleaved_RGBA);
  auto copy = std::async(std::launch::async, [image, handle] {
    if (image.get_width(heif_channel_interleaved) != handle.get_width())
      throw std::runtime_error("stale copied handle");
    return pixels(image);
  });
  auto expected = pixels(image);
  if (copy.get() != expected) throw std::runtime_error("shared plane changed");
  stage = "done";
  return image;
}

void probe(int index, const Bytes& a, const Bytes& b, const std::string& mode) {
  Source src(a, mode), other(b, "ok", false);
  auto notice = src.waiting.get_future();
  std::string stage;
  auto pending = std::async(std::launch::async, [&] { return exercise(src, other, stage); });
  bool waited = notice.wait_for(10s) == std::future_status::ready
      && pending.wait_for(0s) == std::future_status::timeout;
  src.available.set_value();
  int code = 0, subcode = 0;
  std::string result = "-";
  try {
    result = pixels(pending.get());
  } catch (const heif::Error& err) {
    if (err.get_message().empty()) throw std::runtime_error("empty error text");
    code = err.get_code();
    subcode = err.get_subcode();
  }
  if (!waited || src.callbacks > 65536) throw std::runtime_error("missing wakeup or stuck reader");
  std::cout << "cpp," << index << "," << mode << "," << stage << ","
            << code << "/" << subcode << "," << result << "," << int(src.injected > 0)
            << std::endl;
}

#include "p222_late.h"
}

int main(int argc, char **argv) {
  if (argc == 4 && std::string(argv[1]) == "--late") {
    return delayed_inputs(load(argv[2]), load(argv[3]));
  }
  if (argc != 3) return 2;
  const Bytes data[] = {load(argv[1]), load(argv[2])};
  for (int i : {0, 1})
    for (auto op : {"ok", "read", "seek", "timeout", "eof", "rebind", "recover"})
      probe(i, data[i], data[1 - i], op);
}
