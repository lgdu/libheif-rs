// SPDX-License-Identifier: LGPL-3.0-or-later
// Compiled with the unmodified 1.23.7 pipeline. Do not consume the two
// uninitialised corner words from the upstream averaging operator.
TEST_CASE("P23 rounding order") {
    REQUIRE_FALSE(PlatformIsBigEndian());
    heif_color_conversion_options options = {
        .preferred_chroma_downsampling_algorithm = heif_chroma_downsampling_average,
        .preferred_chroma_upsampling_algorithm = heif_chroma_upsampling_bilinear,
        .only_use_preferred_chroma_algorithm = true};
    heif_color_conversion_options_ext ext = {.alpha_composition_mode = heif_alpha_composition_mode_none};
    for (auto [w, h] : {std::pair{1, 9}, {13, 9}, {35, 17}, {31, 1}}) {
        for (int bits : {8, 10, 12}) {
            for (int mode : {0, 1, 2}) {
                const bool transition = mode == 2;
                ColorState src(transition ? heif_colorspace_YCbCr : heif_colorspace_RGB,
                               transition ? heif_chroma_420 : heif_chroma_444, transition,
                               transition ? 8 : bits);
                ColorState full(heif_colorspace_YCbCr, heif_chroma_444, false, bits);
                ColorState half(heif_colorspace_YCbCr, heif_chroma_422, false, bits);
                nclx_default_if_undefined(src);
                if (transition)
                    src.nclx.set_matrix_coefficients(7);
                src.nclx.set_full_range_flag(true);
                for (auto dst : {&full, &half}) {
                    nclx_default_if_undefined(*dst);
                    dst->nclx.set_matrix_coefficients(transition ? 6 : 1);
                    dst->nclx.set_full_range_flag(true);
                }
                auto image = std::make_shared<HeifPixelImage>();
                REQUIRE(MakeTestImage(src, w, h, image.get()));
                std::string key =
                    std::to_string(w) + "-" + std::to_string(bits) + "-" + std::to_string(mode);
                std::ofstream input(key + "-input", std::ios::binary);
                p201_pixels(input, src, *image, w, h, true, 0);
                if (mode == 1) {
                    input.seekp(0);
                    int plane = 0;
                    for (const auto &p : GetPlanes(src, w, h)) {
                        size_t pitch;
                        auto data = image->get_channel_memory(p.channel, &pitch);
                        for (int y = 0; y < h; ++y) {
                            auto row = data + pitch * y;
                            for (int x = 0; x < w; ++x) {
                                int code = (((x / 3 + y * 3) & 7) >> plane) & 1;
                                int value = code * ((1 << bits) - 1);
                                if (bits == 8)
                                    row[x] = value;
                                else
                                    reinterpret_cast<uint16_t *>(row)[x] = value;
                            }
                        }
                        ++plane;
                    }
                    p201_pixels(input, src, *image, w, h, false, 0);
                }
                input.close();
                REQUIRE(input.good());
                auto convert = [&](const ColorState &a, const ColorState &b, auto in, const char *suffix) {
                    ColorConversionPipeline pipe;
                    REQUIRE(pipe.construct_pipeline(a, b, options, ext));
                    const auto plan = pipe.debug_dump_pipeline();
                    std::ofstream(key + suffix + ".plan") << plan;
                    bool corner = b.chroma == heif_chroma_422 &&
                                  plan.find("Op_YCbCr444_to_YCbCr422_average") != std::string::npos;
                    auto result = pipe.convert_image(in, nullptr);
                    if (!result || !*result)
                        FAIL("rounding conversion failed");
                    std::ofstream file(key + suffix, std::ios::binary);
                    p201_pixels(file, b, **result, w, h, false, 0, corner);
                    file.close();
                    REQUIRE(file.good());
                    return *result;
                };
                auto s = convert(src, full, image, "-444");
                if (transition && bits == 8) {
                    // P25: stop at each boundary of the existing pipeline.
                    auto up = full;
                    up.nclx.set_matrix_coefficients(7);
                    ColorState rgb(heif_colorspace_RGB, heif_chroma_444, false, 8);
                    nclx_default_if_undefined(rgb);
                    auto yuv = convert(src, up, image, "-up");
                    auto color = convert(up, rgb, yuv, "-rgb");
                    convert(rgb, full, color, "-back");
                }
                if (!transition) {
                    convert(src, half, image, "-direct");
                    convert(full, half, s, "-staged");
                }
            }
        }
    }
}
