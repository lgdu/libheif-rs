// SPDX-License-Identifier: LGPL-3.0-or-later
#pragma once

#include "worker_common.h"
#include <libheif/heif.h>
#include <libheif/heif_plugin.h>

// The preparation process installs exactly one sink via the public plugin API.
// Stop at the first codec boundary without changing upstream libheif or running
// a second color converter / container parser. Never used by a timed trial.
namespace capture {
constexpr const char* id = "bench-capture";
constexpr heif_error stop{heif_error_Unsupported_feature, heif_suberror_Unspecified,
                          "codec input captured"};
Bytes bytes;

heif_error open(void** state) {
    *state = &bytes;
    return {heif_error_Ok, heif_suberror_Unspecified, nullptr};
}

void install_encoder(heif_compression_format format) {
    static heif_encoder_plugin plugin{};
    plugin.plugin_api_version = 4;
    plugin.compression_format = format;
    plugin.id_name = id;
    plugin.get_plugin_name = [] { return id; };
    plugin.supports_lossy_compression = 1;
    plugin.new_encoder = open;
    plugin.free_encoder = [](void*) {};
    plugin.query_input_colorspace2 = [](void*, heif_colorspace* space, heif_chroma* chroma) {
        *space = heif_colorspace_YCbCr;
        *chroma = heif_chroma_420;
    };
    plugin.encode_image = [](void*, const heif_image* image, heif_image_input_class) noexcept {
        heif_color_profile_nclx* profile = nullptr;
        const auto error = heif_image_get_nclx_color_profile(image, &profile);
        if (error.code != heif_error_Ok) return error;
        const bool srgb = profile->color_primaries == 1 && profile->transfer_characteristics == 13 &&
                          profile->matrix_coefficients == 6 && profile->full_range_flag;
        heif_nclx_color_profile_free(profile);
        if (!srgb || heif_image_get_chroma_format(image) != heif_chroma_420) return stop;
        try {
            for (auto channel : {heif_channel_Y, heif_channel_Cb, heif_channel_Cr}) {
                size_t stride;
                auto* row = heif_image_get_plane_readonly2(image, channel, &stride);
                const int w = heif_image_get_width(image, channel);
                const int h = heif_image_get_height(image, channel);
                if (!row || w <= 0 || h <= 0 || stride < static_cast<size_t>(w) ||
                    heif_image_get_bits_per_pixel_range(image, channel) != 8) {
                    bytes.clear();
                    return stop;
                }
                for (int y = 0; y < h; ++y) {
                    bytes.insert(bytes.end(), row + y * stride, row + y * stride + w);
                }
            }
        } catch (...) {
            bytes.clear();
        }
        return stop;
    };
    if (heif_register_encoder_plugin(&plugin).code) throw BenchError("cannot register I420 sink");
}

void install_decoder() {
    static heif_decoder_plugin plugin{};
    plugin.plugin_api_version = 6;
    plugin.id_name = id;
    plugin.get_plugin_name = [] { return id; };
    plugin.does_support_format = [](heif_compression_format fmt) {
        return (fmt == heif_compression_HEVC || fmt == heif_compression_AV1) ? 1 : 0;
    };
    plugin.new_decoder = open;
    plugin.new_decoder2 = [](void** state, const heif_decoder_plugin_options*) { return open(state); };
    plugin.free_decoder = [](void*) {};
    plugin.push_data2 = [](void*, const void* data, size_t size, uintptr_t) noexcept {
        const auto* start = static_cast<const uint8_t*>(data);
        try {
            if (size) bytes.assign(start, start + size);
        } catch (...) {
            bytes.clear();
        }
        return stop;
    };
    if (heif_register_decoder_plugin(&plugin).code) throw BenchError("cannot register bitstream sink");
}

BenchResult finish(const Task& task, heif_error error, Clock::time_point start) {
    if (error.code != stop.code || bytes.empty() || task.fd < 0 ||
        (task.encoding() && bytes.size() != task.i420_size())) {
        throw BenchError("cannot extract one 8-bit 4:2:0 frame or elementary stream");
    }
    emit(task.fd, bytes.data(), bytes.size());
    return {task.width, task.height, bytes.size(), Clock::now() - start};
}
} // namespace capture
