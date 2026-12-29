// SPDX-License-Identifier: LGPL-3.0-or-later
// Inserted in a temporary copy of v1.23.7/tests/conversion.cc. Leave the
// original generators, shape assertions and reverse PSNR checks in charge.
#include <fstream>
#include <cstdlib>

static const char* pattern = std::getenv("P19_PATTERN");

static void fill_pattern(const ColorState& state, HeifPixelImage* image) {
  int i = 0;
  for (const Plane& p : GetPlanes(state, 12, 8)) {
    size_t stride;
    auto data = image->get_channel_memory(p.channel, &stride);
    int count = num_interleaved_components_per_plane(state.chroma);
    int peak = (1 << p.bit_depth) - 1;
    for (int y = 0; y < p.height; ++y) {
      auto row = data + y * stride;
      for (int j = 0; j < p.width * count; ++j) {
        int x = j / count, k = i + j % count;
        int code = *pattern == 'l' ? ((x == k + 1 || y == k + 2) ? peak : 0)
                                   : ((17*x + 29*y + 73*k) % 256) * peak / 255;
        if (p.bit_depth <= 8) row[j] = static_cast<uint8_t>(code);
        else reinterpret_cast<uint16_t*>(row)[j] = SwapBytesIfNeeded(code, state.chroma);
      }
    }
    ++i;
  }
}

static void record_conversion(const heif_color_conversion_options& opts,
                              const ColorState& in, const ColorState& out,
                              const HeifPixelImage* image) {
  static std::ofstream log("original.csv");
  log << int(opts.only_use_preferred_chroma_algorithm) << ','
      << int(opts.preferred_chroma_downsampling_algorithm) << ','
      << int(opts.preferred_chroma_upsampling_algorithm);
  for (const auto* state : {&in, &out}) {
    log << ',' << state->colorspace << ':' << state->chroma << ':'
        << state->has_alpha() << ':' << state->get_uniform_color_bits_per_pixel()
        << ':' << state->nclx.get_matrix_coefficients() << ':'
        << state->nclx.get_full_range_flag();
  }
  if (image) {
    // The fixture is constant per plane. Verify uniformity before retaining
    // one value per component in declared plane/channel order.
    for (const Plane& p : GetPlanes(out, 12, 8)) {
      size_t stride;
      auto data = image->get_channel_memory(p.channel, &stride);
      int count = num_interleaved_components_per_plane(out.chroma);
      const auto at = [&](int i, int j) {
        auto row = data + j * stride;
        return p.bit_depth <= 8 ? int(row[i])
            : int(SwapBytesIfNeeded(reinterpret_cast<const uint16_t*>(row)[i], out.chroma));
      };
      if (pattern) {
        for (int y = 0; y < p.height; ++y)
          for (int x = 0; x < p.width * count; ++x)
            log << ',' << at(x, y);
        continue;
      }
      for (int k = 0; k < count; k++) {
        int value = at(k, 0);
        for (int y = 0; y < p.height; y++)
          for (int x = 0; x < p.width; x++)
            if (at(x * count + k, y) != value) FAIL("non-uniform conversion");
        log << ',' << value;
      }
    }
  } else {
    log << ",unsupported";
  }
  log << '\n';
  if (!log) FAIL("cannot record conversion");
}
