// SPDX-License-Identifier: LGPL-3.0-or-later
#include "display.h"
#include <libheif/heif_cxx.h>
#include <memory>

int main(int argc,char **argv) {
    assert(argc==5);
    init(argv[1]);
    {
        const bool avif=!strcmp(argv[2],"avif");
        heif::Context ctx;
        heif::Image i;
        i.create(64,64,heif_colorspace_RGB,heif_chroma_interleaved_RGB);
        i.add_plane(heif_channel_interleaved,64,64,8);
        size_t stride;
        auto *data=i.get_plane2(heif_channel_interleaved,&stride);
        fill(data,stride,64,64,3);
        heif::Encoder enc(avif?heif_compression_AV1:heif_compression_HEVC);
        if(avif) {
            enc.set_integer_parameter("speed",6);
            enc.set_integer_parameter("threads",1);
        } else {
            enc.set_parameter("preset","fast");
            enc.set_parameter("x265:pools","none");
            enc.set_parameter("x265:frame-threads","1");
        }
        auto image=ctx.encode_image(i,enc);
        auto h=image.get_raw_image_handle();
        std::unique_ptr<heif_context,decltype(&heif_context_free)> raw(heif_image_handle_get_context(h),heif_context_free);
        assert(raw);
        brands(raw.get());
        image.set_content_light_level(light);
        image.set_mastering_display_colour_volume(mastering);
        image.set_nominal_diffuse_white_luminance(2030000);
        assert(image.has_content_light_level() && image.has_mastering_display_colour_volume());
        assert(image.get_content_light_level().max_content_light_level==1000);
        assert(image.has_nominal_diffuse_white_luminance());
        assert(image.get_nominal_diffuse_white_luminance()==2030000);
        assert(image.get_mastering_display_colour_volume().white_point_y==16450);
        heif_image_handle_set_ambient_viewing_environment(h,&ambient);
        heif_image_handle_set_pixel_aspect_ratio(h,4,3);
        finish(raw.get(),h,argv[4]);
    }
    heif_deinit();
}
