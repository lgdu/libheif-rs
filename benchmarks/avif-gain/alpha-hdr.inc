// SPDX-License-Identifier: LGPL-3.0-or-later
// Correctness oracle only. Packed RGBA from libheif has already converted
// coverage to the base depth. Read native alpha separately, at full precision.
void check_alpha_hdr(heif_image_handle* base, const Plane& map, const Tmap& metadata,
                     int workers, bool verify) {
    auto rgb = decode(base);
    if (map.depth != 8 || map.components != metadata.sets || (!verify && metadata.sets != 3) ||
        2 * rgb.w < map.w || 2 * rgb.h < map.h || rgb.w > 8 * map.w || rgb.h > 8 * map.h)
        throw Error("unexpected gain layout");
    auto opts = own(heif_decoding_options_alloc(), heif_decoding_options_free);
#ifndef AVIF_GAIN_REFERENCE
    opts->decoder_id = "libde265";
#endif
    opts->num_codec_threads = 1;
    opts->strict_decoding = 1;
    opts->output_image_nclx_profile_passthrough = 1;
    heif_image* raw = nullptr;
    check(heif_decode_image(base, &raw, heif_colorspace_undefined, heif_chroma_undefined, opts.get()));
    auto native = own(raw, heif_image_release);
    const bool prem = heif_image_handle_is_premultiplied_alpha(base);
    const auto channel = heif_channel_Alpha;
    const int depth = heif_image_get_bits_per_pixel_range(raw, channel);
    const int step = depth == 8 ? 1 : 2;
    size_t stride = 0;
    const auto alpha = heif_image_get_plane_readonly2(raw, channel, &stride);
    if (!heif_image_handle_has_alpha_channel(base) || !alpha || (depth != 8 && depth != 10 && depth != 12) ||
        heif_image_get_width(raw, channel) != rgb.w || heif_image_get_height(raw, channel) != rgb.h ||
        heif_image_get_bits_per_pixel(raw, channel) != 8 * step || stride < size_t(rgb.w) * step ||
        bool(heif_image_is_premultiplied_alpha(raw)) != prem)
        throw Error("unexpected native alpha layout or association");
    const int alpha_max = (1 << depth) - 1;
    const int rgb_max = (1 << rgb.depth) - 1;
    const size_t row = size_t(rgb.w) * 3 * (rgb.depth == 8 ? 1 : 2);
    // The encoder round-trip test also needs to verify the actual input
    // renditions. RGB8 is lossless. For PQ/HLG take native Y10 before
    // converting limited-range BT.2020 to RGB, to verify 4:2:0 encoding.
    if (verify) {
        std::fprintf(stderr, "%d %d %d %d %d %d %d %.17g %.17g %d\n",
                     rgb.w, rgb.h, map.w, map.h, metadata.sets, metadata.source,
                     metadata.transfer, metadata.base_stops, metadata.alt_stops, int(metadata.use_base));
        for (int c = 0; c < metadata.sets; ++c) {
            const auto& g = metadata.gain_params[c];
            std::fprintf(stderr, "%.17g %.17g %.17g %.17g %.17g\n",
                         g.minimum, g.maximum, g.gamma, g.base_offset, g.alt_offset);
        }
        for (int y = 0; y < map.h; ++y) emit(map.row(y), size_t(map.w) * map.components);
        if (rgb.depth == 8) {
            for (int y = 0; y < rgb.h; ++y) emit(rgb.row(y), row);
        } else {
            size_t pitch = 0;
            const auto luma = heif_image_get_plane_readonly2(raw, heif_channel_Y, &pitch);
            if (!luma || pitch < size_t(rgb.w)*2 ||
                heif_image_get_width(raw, heif_channel_Y) != rgb.w ||
                heif_image_get_height(raw, heif_channel_Y) != rgb.h ||
                heif_image_get_bits_per_pixel_range(raw, heif_channel_Y) != 10)
                throw Error("expected native Y10");
            for (int y = 0; y < rgb.h; ++y) emit(luma + pitch*y, size_t(rgb.w)*2);
        }
    }
    std::vector<uint8_t> straight(row * rgb.h);
    std::vector<uint16_t> coverage(size_t(rgb.w) * rgb.h);
    for (int y = 0; y < rgb.h; ++y) {
        auto dst = straight.data() + y * row;
        const auto src = rgb.row(y);
        const auto mask = alpha + y * stride;
        for (int x = 0; x < rgb.w; ++x) {
            const int a = step == 1 ? mask[x] : mask[2*x] + 256 * mask[2*x+1];
            if (a > alpha_max) throw Error("alpha outside declared precision");
            coverage[size_t(y) * rgb.w + x] = uint16_t(std::lround(65535. * a / alpha_max));
            for (int c = 3*x; c < 3*x+3; ++c) {
                int code = rgb.depth == 8 ? src[c] : src[2*c] + 256 * src[2*c+1];
                if (code > rgb_max) throw Error("invalid colour code");
                if (prem) code = a ? int(std::min<long>(rgb_max, std::lround(double(code) * alpha_max / a))) : 0;
                if (rgb.depth == 8) dst[c] = uint8_t(code);
                else {
                    dst[2*c] = uint8_t(code);
                    dst[2*c+1] = uint8_t(code >> 8);
                }
            }
        }
    }
    rgb.bytes = straight.data();
    rgb.stride = row;
    auto linear = composite(rgb, map, metadata, workers, true);
    std::vector<uint16_t> result(coverage.size() * 4);
    for (size_t i = 0; i < coverage.size(); ++i) {
        if (!prem || coverage[i]) std::copy_n(linear.get() + 3*i, 3, result.data() + 4*i);
        result[4*i+3] = coverage[i];
    }
    std::fprintf(stderr, "%d %d %d\n", rgb.depth, depth, int(prem));
    emit(result.data(), result.size() * sizeof(uint16_t));
}
