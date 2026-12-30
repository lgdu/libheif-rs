// SPDX-License-Identifier: LGPL-3.0-or-later
// Standalone read using the original libheif headers on both architectures.
#include <libheif/heif.h>
#include <cstdio>
#include <cstring>
#include <memory>
#include <stdexcept>

static const char* stage = "read";
static void check(heif_error e) {
    if (e.code != heif_error_Ok) throw e;
}

int main(int argc,char** argv) try {
    if (argc != 4) return 2;
    using namespace std;
    const bool rgb = strcmp(argv[3], "rgb") == 0;
    unique_ptr<heif_context, decltype(&heif_context_free)> ctx(heif_context_alloc(),heif_context_free);
    check(heif_context_read_from_file(ctx.get(),argv[1],nullptr));
    stage = "handle";
    heif_image_handle* h=nullptr;
    check(heif_context_get_primary_image_handle(ctx.get(), &h));
    unique_ptr<heif_image_handle,decltype(&heif_image_handle_release)> handle(h,heif_image_handle_release);
    unique_ptr<heif_decoding_options,decltype(&heif_decoding_options_free)> opts(heif_decoding_options_alloc(),heif_decoding_options_free);
    opts->num_codec_threads=1;
    if (strcmp(argv[2],"auto")!=0) opts->decoder_id=argv[2];
    heif_image* decoded=nullptr;
    stage = "decode";
    check(heif_decode_image(h,&decoded,rgb ? heif_colorspace_RGB : heif_colorspace_undefined,
              rgb ? heif_chroma_interleaved_RGB : heif_chroma_undefined,opts.get()));
    unique_ptr<heif_image,decltype(&heif_image_release)> image(decoded,heif_image_release);
    if (!decoded) return 3;
    for (auto channel : {heif_channel_Y, heif_channel_Cb, heif_channel_Cr,
                         heif_channel_Alpha, heif_channel_interleaved,
                         heif_channel_R, heif_channel_G, heif_channel_B}) {
        if (!heif_image_has_channel(decoded,channel)) continue;
        size_t stride=0;
        auto p=heif_image_get_plane_readonly2(decoded,channel,&stride);
        int width=heif_image_get_width(decoded,channel), height=heif_image_get_height(decoded,channel);
        int bits=heif_image_get_bits_per_pixel_range(decoded,channel);
        if (!p || width<=0 || height<=0 || bits<1 || bits>16) return 4;
        size_t bytes=static_cast<size_t>(width)*(bits>8 ? 2:1)*(channel==heif_channel_interleaved?3:1);
        if (bytes>stride) return 4;
        fprintf(stderr,"%d.%dx%d.%d ",channel,width,height,bits);
        for (int y=0;y<height;y++) if (fwrite(p+y*stride,1,bytes,stdout)!=bytes) return 5;
    }
    return 0;
} catch (heif_error e) {
    fprintf(stderr,"%s %d/%d\n",stage,e.code,e.subcode);
    return 1;
}
