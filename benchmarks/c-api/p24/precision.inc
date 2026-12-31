// SPDX-License-Identifier: LGPL-3.0-or-later
// Use all 256 input code values. No YUV matrix or subsampling in this control.
TEST_CASE("P24 RGB expansion") {
    const int w = 256, h = 3;
    for (bool alpha : {false, true}) {
        ColorState src(heif_colorspace_RGB, heif_chroma_444, alpha, 8);
        nclx_default_if_undefined(src);
        auto im = std::make_shared<HeifPixelImage>();
        REQUIRE(MakeTestImage(src, w, h, im.get()));
        int channel = 0;
        for (const auto &plane : GetPlanes(src, w, h)) {
            size_t stride;
            auto data = im->get_channel_memory(plane.channel, &stride);
            REQUIRE(data);
            REQUIRE(stride >= size_t(w));
            for (int y = 0; y < h; ++y)
                for (int x = 0; x < w; ++x)
                    data[y * stride + x] = uint8_t(x + y * 73 + channel * 41);
            ++channel;
        }
        REQUIRE(channel == 3 + int(alpha));
        heif_color_conversion_options options = {
            .preferred_chroma_downsampling_algorithm = heif_chroma_downsampling_average,
            .preferred_chroma_upsampling_algorithm = heif_chroma_upsampling_bilinear,
            .only_use_preferred_chroma_algorithm = true};
        heif_color_conversion_options_ext ext = {.alpha_composition_mode = heif_alpha_composition_mode_none};
        for (int bits : {10, 12}) {
            for (auto chroma : {heif_chroma_444,
                                alpha ? heif_chroma_interleaved_RRGGBBAA_LE : heif_chroma_interleaved_RRGGBB_LE,
                                alpha ? heif_chroma_interleaved_RRGGBBAA_BE : heif_chroma_interleaved_RRGGBB_BE}) {
                ColorState dst(heif_colorspace_RGB, chroma, alpha, bits);
                nclx_default_if_undefined(dst);
                ColorConversionPipeline pipe;
                REQUIRE(pipe.construct_pipeline(src, dst, options, ext));
                auto result = pipe.convert_image(im, nullptr);
                if (!result || !*result) FAIL("RGB expansion failed");
                std::ofstream file("rgb-" + std::to_string(bits) + "-" + std::to_string(alpha) +
                                   "-" + std::to_string(chroma), std::ios::binary);
                p201_pixels(file, dst, **result, w, h, false, 0);
                file.close();
                REQUIRE(file.good());
            }
        }
    }
}
