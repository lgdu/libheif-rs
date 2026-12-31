// SPDX-License-Identifier: LGPL-3.0-or-later
// Build once with the upstream headers, run with both providers.
#include "author.h"
#include <libheif/heif_cxx.h>
#include <utility>

namespace {
struct Reject : heif::Context::Writer {
    int calls = 0;
    heif_error write(const void*, size_t) override {
        ++calls;
        return {heif_error_Encoding_error, heif_suberror_Unspecified, "deliberate write error"};
    }
};

heif::ImageHandle encode(heif::Context& ctx, bool avif) {
    heif::Encoder encoder(avif ? heif_compression_AV1 : heif_compression_HEVC);
    if (avif) {
        encoder.set_integer_parameter("threads", 1);
    } else {
        encoder.set_parameter("x265:pools", "none");
        encoder.set_parameter("x265:frame-threads", "1");
    }
    heif::Image image;
    int w = avif ? 96 : 64;
    image.create(w, 64, heif_colorspace_RGB, heif_chroma_interleaved_RGB);
    image.add_plane(heif_channel_interleaved, w, 64, 8);
    size_t stride;
    auto p = image.get_plane2(heif_channel_interleaved, &stride);
    fill(p, stride, w, 64, 3);
    return ctx.encode_image(image, encoder);
}

void write_pair(const char* path, int primary) {
    heif::Context owner;
    auto hevc = encode(owner, false);
    auto av1 = encode(owner, true);
    auto ctx = std::move(owner);
    ctx.set_primary_image(primary ? av1 : hevc);
    // Fail in the callback, without throwing through a C call. The C++
    // wrapper must propagate the error and leave the handles usable.
    auto retained = primary ? av1 : hevc;
    Reject reject;
    try {
        ctx.write(reject);
        assert(false && "writer error was swallowed");
    } catch (const heif::Error& e) {
        assert(e.get_code() == heif_error_Encoding_error && reject.calls == 1);
        assert(retained.get_width() == (primary ? 96 : 64));
    }
    ctx.write_to_file(path);
}

std::vector<heif::ImageHandle> retain(const char* path, int primary, bool can_rewrite) {
    heif::Context ctx;
    ctx.read_from_file(path);
    const auto ids = ctx.get_list_of_top_level_image_IDs();
    assert(ids.size() == 2);
    assert(ctx.get_primary_image_ID() == ids.at(primary));
    auto selected = ctx.get_primary_image_handle();
    assert(selected.get_width() == (primary ? 96 : 64));
    std::vector<heif::ImageHandle> handles;
    for (auto id : ids) {
        auto h = ctx.get_image_handle(id);
        auto copy = h;
        handles.push_back(std::move(copy));
    }
    Reject reject;
    try {
        ctx.write(reject);
        assert(false && "write error was swallowed");
    } catch (const heif::Error& e) {
        if (can_rewrite) {
            assert(e.get_code() == heif_error_Encoding_error && reject.calls == 1);
            assert(e.get_message() == "deliberate write error");
        } else {
            assert(e.get_code() == heif_error_Unsupported_feature && !reject.calls);
        }
        assert(selected.get_width() == (primary ? 96 : 64));
    }
    return handles;
}

void read_pair(const char* path, int primary, bool can_rewrite) {
    auto handles = retain(path, primary, can_rewrite);
    for (int i : {1, 0}) {
        auto& h = handles.at(i);
        assert(h.get_width() == (i ? 96 : 64) && h.get_height() == 64);
        heif::Image image = h.decode_image(heif_colorspace_RGB, heif_chroma_interleaved_RGBA);
        size_t stride;
        const auto p = image.get_plane2(heif_channel_interleaved, &stride);
        assert(p && stride >= static_cast<size_t>(4 * h.get_width()));
        uint64_t hash = UINT64_C(14695981039346656037);
        for (int y = 0; y < h.get_height(); ++y) {
            for (int x = 0; x < 4 * h.get_width(); ++x)
                hash = (hash ^ p[y * stride + x]) * UINT64_C(1099511628211);
        }
        printf("%d,%d,%d,%d,%016llx\n", primary, i, h.get_width(), h.get_height(),
               static_cast<unsigned long long>(hash));
    }
}
}

int main(int argc, char** argv) {
    assert(argc == 5);
    init(argv[1]);
    try {
        int primary = std::stoi(argv[4]);
        if (std::string(argv[2]) == "write") write_pair(argv[3], primary);
        else {
            const std::string mode(argv[2]);
            assert(mode == "read" || mode == "read-writeback");
            read_pair(argv[3], primary, mode == "read-writeback");
        }
    } catch (const heif::Error& err) {
        fprintf(stderr, "%d/%d %s\n", err.get_code(), err.get_subcode(), err.get_message().c_str());
        return 2;
    }
    heif_deinit();
}
