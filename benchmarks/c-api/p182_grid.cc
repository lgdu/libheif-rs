// SPDX-License-Identifier: LGPL-3.0-or-later
// Compile once against libheif 1.23.7. The Python runner switches libraries.
#include <libheif/heif.h>
#include <algorithm>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <string>

static void check(heif_error result, int line) {
    if (result.code) {
        std::fprintf(stderr, "line %d: %d/%d %s\n", line, result.code, result.subcode, result.message);
        std::exit(2);
    }
}
#define OK(expr) check(expr, __LINE__)
#define REQUIRE(expr) do { if (!(expr)) { std::fprintf(stderr, "line %d: %s\n", __LINE__, #expr); std::exit(3); } } while (0)

static constexpr heif_channel channels[] = {
    heif_channel_Y, heif_channel_Cb, heif_channel_Cr, heif_channel_Alpha
};

static heif_image* tile(int w, int h, int slot, int depth, int mask, bool padded, bool sub) {
    heif_image* image = nullptr;
    int width = padded ? 64 : w, height = padded ? 64 : h;
    OK(heif_image_create(width, height, heif_colorspace_YCbCr,
                         sub ? heif_chroma_420 : heif_chroma_444, &image));
    for (auto channel : channels) {
        int bits = channel == heif_channel_Alpha ? mask : depth;
        if (!bits) continue;
        int step = bits > 8 ? 2 : 1;
        int s = sub && (channel == heif_channel_Cb || channel == heif_channel_Cr) ? 2 : 1;
        int cols = (width+s-1)/s, rows = (height+s-1)/s;
        OK(heif_image_add_plane(image, channel, cols, rows, bits));
        size_t stride;
        auto plane = heif_image_get_plane2(image, channel, &stride);
        REQUIRE(plane && stride >= size_t(step * cols));
        for (int y = 0; y < rows; ++y) {
            for (int x = 0; x < cols; ++x) {
                int u = std::min(x, (w-1)/s), v = std::min(y, (h-1)/s);
                uint16_t value = (u*57 + v*39 + channel*55 + slot*193) % (1 << bits);
                auto dst = plane + y*stride + x*step;
                if (step == 2) std::memcpy(dst, &value, 2);
                else *dst = uint8_t(value);
            }
        }
    }
    if (mask) heif_image_set_premultiplied_alpha(image, 1);
    return image;
}

static void write_grid(heif_context* ctx, const char* name, std::string mode,
                       int w, int h, int bits, int mask, int orientation, bool sub) {
    const bool branded = mode.compare(0, 8, "branded-") == 0;
    if (branded) mode.erase(0, 8);
    auto codec = std::string(name).find(".avif") == std::string::npos ?
        heif_compression_HEVC : heif_compression_AV1;
    heif_encoder* enc = nullptr;
    OK(heif_context_get_encoder_for_format(ctx, codec, &enc));
    OK(heif_encoder_set_lossless(enc, 1));
    OK(heif_encoder_set_parameter_string(enc, "chroma", sub ? "420" : "444"));
    auto options = heif_encoding_options_alloc();
    options->image_orientation = static_cast<heif_orientation>(orientation);
    heif_image_handle* handle = nullptr;
    heif_image* tiles[4];
    for (int i = 0; i < 4; ++i) {
        tiles[i] = tile(i%2 ? w-64 : 64, i/2 ? h-64 : 64, i, bits, mask, mode=="padded", sub);
    }
    if (mode == "batch" || mode == "retry") {
        if (mode == "retry") {
            auto original = tiles[1];
            for (auto bad : {tile(w==65 ? 2 : w-65,64,1,bits,mask,false,sub), tile(w-64,64,1,bits,0,false,sub),
                             tile(w-64,64,1,bits,8,false,sub), static_cast<heif_image*>(nullptr)}) {
                tiles[1] = bad;
                REQUIRE(heif_context_encode_grid(ctx, tiles, 2, 2, enc, options, &handle).code);
                REQUIRE(!handle && heif_context_get_number_of_top_level_images(ctx) == 0);
                if (bad) heif_image_release(bad);
            }
            tiles[1] = original;
        }
        OK(heif_context_encode_grid(ctx, tiles, 2, 2, enc, options, &handle));
    } else {
        OK(heif_context_add_grid_image(ctx, w, h, 2, 2, options, &handle));
        for (int i = 0; i < 4; i++)
            OK(heif_context_add_image_tile(ctx, handle, i%2, i/2, tiles[i], enc));
    }
    REQUIRE(heif_image_get_width(tiles[3], heif_channel_Y) == (mode=="padded" ? 64 : w-64));
    if (branded) {
        REQUIRE(codec == heif_compression_AV1);
        heif_context_set_major_brand(ctx, heif_fourcc('a', 'v', 'i', 'f'));
        heif_context_add_compatible_brand(ctx, heif_fourcc('a', 'v', 'i', 'f'));
    }
    OK(heif_context_write_to_file(ctx, name));
    heif_encoding_options_free(options);
    heif_image_handle_release(handle);
    for (auto t : tiles) heif_image_release(t);
    heif_encoder_release(enc);
}

static void dump(heif_image* image) {
    for (auto c : channels) {
        if (!heif_image_has_channel(image,c)) continue;
        int bits = heif_image_get_bits_per_pixel_range(image,c);
        int w = heif_image_get_width(image,c), h = heif_image_get_height(image,c);
        size_t stride = 0, n = size_t(w) * (bits > 8 ? 2 : 1);
        auto p = heif_image_get_plane_readonly2(image,c,&stride);
        REQUIRE(p && stride >= n && w > 0 && h > 0);
        std::printf("%d,%d,%d,%d\n", c,w,h,bits);
        for (int y = 0; y < h; ++y)
            REQUIRE(std::fwrite(p + y*stride,1,n,stdout) == n);
    }
    heif_image_release(image);
}

static void read_grid(heif_context* ctx, const char* name, bool tiled, int sub, int threads) {
    OK(heif_context_read_from_file(ctx,name,nullptr));
    heif_context_set_max_decoding_threads(ctx,threads);
    heif_image_handle* handle = nullptr;
    OK(heif_context_get_primary_image_handle(ctx, &handle));
    std::printf("%d,%d,%d,%d\n", heif_image_handle_get_width(handle), heif_image_handle_get_height(handle),
                !!heif_image_handle_has_alpha_channel(handle), !!heif_image_handle_is_premultiplied_alpha(handle));
    heif_image* frame = nullptr;
    auto chroma = sub == 2 ? heif_chroma_422 : sub ? heif_chroma_420 : heif_chroma_444;
    if (tiled) {
        for (int i : {3,0,2,1,3}) {
            OK(heif_image_handle_decode_image_tile(handle,&frame,heif_colorspace_YCbCr,chroma,nullptr,i%2,i/2));
            dump(frame);
        }
    } else {
        OK(heif_decode_image(handle,&frame,heif_colorspace_YCbCr,chroma,nullptr));
        dump(frame);
    }
    heif_image_handle_release(handle);
}

int main(int argc, char** argv) {
    if (argc != 9) return 1;
    OK(heif_init(nullptr));
    auto ctx = heif_context_alloc();
    std::string mode = argv[1];
    int sub = std::atoi(argv[8]);
    if (mode=="grid" || mode=="tili")
        read_grid(ctx,argv[2],mode=="tili",sub,std::atoi(argv[7]));
    else
        write_grid(ctx,argv[2],mode,std::atoi(argv[3]),std::atoi(argv[4]),std::atoi(argv[5]),
                   std::atoi(argv[6]),std::atoi(argv[7]),sub);
    heif_context_free(ctx);
    heif_deinit();
}
