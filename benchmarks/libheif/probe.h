// SPDX-License-Identifier: LGPL-3.0-or-later
#pragma once

#include "worker_common.h"
#include <plugin_registry.h>

// v1.23.7 only. Read the pinned encoder descriptor definition from the
// verified source tree. heif_decoding.cc returns the decoder plugin itself
// as the opaque descriptor. Register a local copy, never edit library state
// through an opaque pointer. Each process handles just one coded image.
namespace probe {
constexpr const char* id = "bench-observed";
PluginStats stats;

long high_water() {
    rusage usage{};
    return getrusage(RUSAGE_SELF, &usage) == 0 ? usage.ru_maxrss : 0;
}

template<class F, class... Args>
heif_error timed(F fn, Args... args) {
    if (!stats.entry_kib) stats.entry_kib = high_water();
    const auto start = Clock::now();
    auto status = fn(args...);
    stats.elapsed += Clock::now() - start;
    stats.exit_kib = high_water();
    return status;
}

void encoder(const heif_encoder_descriptor* descriptor) {
    static const auto* original = descriptor->plugin;
    if (original->plugin_api_version != 4 || !original->encode_image ||
        !original->get_compressed_data) throw BenchError("unexpected encoder interface");
    static auto copy = *original;
    copy.id_name = id;
    copy.init_plugin = nullptr;
    copy.cleanup_plugin = nullptr;
    copy.encode_image = [](auto... args) { return timed(original->encode_image, args...); };
    copy.get_compressed_data = [](auto... args) { return timed(original->get_compressed_data, args...); };
    if (heif_register_encoder_plugin(&copy).code) throw BenchError("cannot time encoder");
}

void decoder(heif_compression_format format, const char* expected) {
    const heif_decoder_descriptor* descriptor = nullptr;
    if (heif_get_decoder_descriptors(format, &descriptor, 1) != 1 ||
        std::strcmp(heif_decoder_descriptor_get_id_name(descriptor), expected)) {
        throw BenchError("unexpected decoder");
    }
    static const auto* original = reinterpret_cast<const heif_decoder_plugin*>(descriptor);
    if (original->plugin_api_version < 5 || !original->new_decoder2 || !original->push_data2 ||
        !original->flush_data || !original->decode_next_image2) {
        throw BenchError("unexpected decoder interface");
    }
    static auto copy = *original;
    copy.id_name = id;
    copy.init_plugin = nullptr;
    copy.deinit_plugin = nullptr;
    copy.new_decoder2 = [](auto... args) { return timed(original->new_decoder2, args...); };
    copy.push_data2 = [](auto... args) { return timed(original->push_data2, args...); };
    copy.flush_data = [](auto... args) { return timed(original->flush_data, args...); };
    copy.decode_next_image2 = [](auto... args) { return timed(original->decode_next_image2, args...); };
    if (heif_register_decoder_plugin(&copy).code) throw BenchError("cannot time decoder");
}
} // namespace probe
