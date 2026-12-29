// SPDX-License-Identifier: LGPL-3.0-or-later
// Appended only to a temporary copy of tests/conversion.cc. The library,
// operator selection and actual color conversion code remain unmodified.
#include <cstdlib>
#include <fstream>

static void p201_pixels(std::ostream& out, const ColorState& s, HeifPixelImage& image,
                        int w, int h, bool fill, int pattern, bool corner = false) {
  int plane = 0;
  for (const auto& p : GetPlanes(s, w, h)) {
    size_t pitch;
    auto data = image.get_channel_memory(p.channel, &pitch);
    const int count = num_interleaved_components_per_plane(s.chroma);
    const int bytes = p.bit_depth > 8 ? 2 : 1;
    const int peak = (1 << p.bit_depth) - 1;
    if (!data || image.get_bits_per_pixel(p.channel) != p.bit_depth ||
        image.get_width(p.channel) != p.width || image.get_height(p.channel) != p.height ||
        pitch < size_t(p.width * count * bytes)) {
      FAIL("upstream plane layout differs from the requested state");
    }
    for (int y = 0; y < p.height; ++y) {
      auto row = data + y * pitch;
      if (fill) {
        for (int j = 0; j < p.width * count; ++j) {
          const int x = j / count, c = plane + j % count;
          // Exercise low bits at every depth and saturate thin outer edges.
          int value = (17 + 191*x + 131*y + 13*x*y + 523*c) & peak;
          if (pattern) {
            value = ((x == p.width - 1 || y == p.height - 1) ^ (c & 1)) ? peak : 0;
          }
          if (bytes == 1) row[j] = static_cast<uint8_t>(value);
          else reinterpret_cast<uint16_t*>(row)[j] = SwapBytesIfNeeded(value, s.chroma);
        }
      }
      // 1.23.7 chroma_sampling.cc:386 stops one row too soon. Omit the
      // two unwritten words from the oracle. No other sample is skipped.
      const bool missing = corner && y == p.height - 1 &&
          (p.channel == heif_channel_Cb || p.channel == heif_channel_Cr);
      out.write(reinterpret_cast<const char*>(row), (p.width * count - missing) * bytes);
      if (missing) out.write("\0\0", bytes);
    }
    ++plane;
  }
}

TEST_CASE("P20 color edges") {
  REQUIRE_FALSE(PlatformIsBigEndian()); // planar words use LE on the two runners
  const int w = std::stoi(std::getenv("P201_W"));
  const int h = std::stoi(std::getenv("P201_H"));
  const int pattern = std::stoi(std::getenv("P201_PATTERN"));
  auto states = GetAllColorStates(GetSupportedMatrices());
  REQUIRE(states.size() == 112);
  std::ofstream out("edges.bin", std::ios::binary);
  out.write("P201", 4);
  out.put(w).put(h).put(pattern).put(states.size());
  for (auto& s : states) {
    nclx_default_if_undefined(s);
    out.put(s.colorspace).put(s.chroma).put(s.has_alpha())
       .put(s.get_uniform_color_bits_per_pixel()).put(s.nclx.get_matrix_coefficients())
       .put(s.nclx.get_full_range_flag());
  }
  for (const auto& src : states) {
    auto input = std::make_shared<HeifPixelImage>();
    REQUIRE(MakeTestImage(src, w, h, input.get()));
    p201_pixels(out, src, *input, w, h, true, pattern);
    for (const auto& dst : states) {
      for (int policy = 0; policy < 7; ++policy) {
        const int d = policy ? 1 + (policy - 1) / 2 : 1;
        const int u = policy ? 1 + (policy - 1) % 2 : 1;
        heif_color_conversion_options options = {
          .preferred_chroma_downsampling_algorithm = static_cast<heif_chroma_downsampling_algorithm>(d),
          .preferred_chroma_upsampling_algorithm = static_cast<heif_chroma_upsampling_algorithm>(u),
          .only_use_preferred_chroma_algorithm = policy != 0
        };
        heif_color_conversion_options_ext ext = {.alpha_composition_mode = heif_alpha_composition_mode_none};
        ColorConversionPipeline pipeline;
        const bool supported = pipeline.construct_pipeline(src, dst, options, ext);
        const bool corner = supported && (w & 1) && dst.chroma == heif_chroma_422 &&
            pipeline.debug_dump_pipeline().find("Op_YCbCr444_to_YCbCr422_average") != std::string::npos;
        out.put(policy).put(corner ? 2 : supported);
        if (!supported) continue;
        auto image = pipeline.convert_image(input, nullptr);
        if (!image || !*image) FAIL("conversion failed after successful route construction");
        p201_pixels(out, dst, **image, w, h, false, pattern, corner);
      }
    }
  }
  out.flush();
  REQUIRE(out.good());
}
