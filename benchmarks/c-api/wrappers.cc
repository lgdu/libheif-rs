// SPDX-License-Identifier: LGPL-3.0-or-later
#include "author.h"
#include <libheif/heif_cxx.h>
#include <fstream>
#include <iterator>

static void wrappers(const char *path){
    heif::Error empty,ok(heif_error_success),bad(heif_error_Usage_error,heif_suberror_Unspecified,"invalid");
    assert(!empty&&!ok&&bad&&bad.get_code()==heif_error_Usage_error);
    std::ifstream stream(path,std::ios::binary);
    std::vector<char> data((std::istreambuf_iterator<char>(stream)),{});
    assert(!data.empty());
    for(bool borrow:{true,false}){
        heif::Context c;
        heif::Context::ReadingOptions opt;
        if(borrow)c.read_from_memory_without_copy(data.data(),data.size(),opt);
        else c.read_from_memory(data.data(),data.size(),opt);
        auto h=c.get_primary_image_handle();
        assert(h.get_raw_image_handle()&&!h.is_premultiplied_alpha());
        printf("primary %d %d %d %d\n",h.get_ispe_width(),h.get_ispe_height(),
            h.get_luma_bits_per_pixel(),h.get_chroma_bits_per_pixel());
    }
    heif::Image i;
    i.create(24,24,heif_colorspace_RGB,heif_chroma_interleaved_RGB);
    i.add_plane(heif_channel_interleaved,24,24,8);
    assert(i.get_colorspace()==heif_colorspace_RGB&&i.get_chroma_format()==heif_chroma_interleaved_RGB);
    assert(i.has_channel(heif_channel_interleaved)&&i.get_bits_per_pixel(heif_channel_interleaved)==24);
    int stride=0;
    auto *p=i.get_plane(heif_channel_interleaved,&stride);
    fill(p,stride,24,24,3);
    auto small=i.scale_image(12,12,heif::Image::ScalingOptions());
    assert(small.get_width(heif_channel_interleaved)==12);
    i.set_premultiplied_alpha(true);
    assert(i.is_premultiplied_alpha());
    heif::ColorProfile_nclx n;
    n.set_color_primaties(heif_color_primaries_ITU_R_BT_709_5);
    i.set_raw_color_profile(heif_color_profile_type_prof,{1,2,3,4});
    assert(i.get_raw_color_profile().size()==4);
    i.set_content_light_level({1000,400});
    heif_mastering_display_colour_volume m={};
    m.max_display_mastering_luminance=123;
    i.set_mastering_display_colour_volume(m);
    assert(i.has_content_light_level()&&i.get_content_light_level().max_content_light_level==1000);
    assert(i.has_mastering_display_colour_volume()&&i.get_mastering_display_colour_volume().max_display_mastering_luminance==123);
    for(auto format:{heif_compression_HEVC,heif_compression_AV1}){
        auto descriptors=heif::EncoderDescriptor::get_encoder_descriptors(format,format==heif_compression_HEVC?"x265":"aom");
        assert(descriptors.size()==1);
        auto d=descriptors.front();
        assert(!d.get_name().empty()&&d.get_compression_format()==format);
        assert(d.supports_lossy_compression()&&d.supportes_lossy_compression());
        assert(d.supports_lossless_compression()&&d.supportes_lossless_compression());
        auto e=d.get_encoder();
        auto params=e.list_parameters();
        for(auto &param:params){
            auto name=param.get_name();
            printf("%s %s %d ",d.get_id_name().c_str(),name.c_str(),param.get_type());
            if(param.is_integer()){
                int lo=0,hi=0;
                if(param.get_valid_integer_range(lo,hi))printf("%d %d",lo,hi);
            }else if(param.is_string()){
                for(auto &s:param.get_valid_string_values())printf("%s ",s.c_str());
            }else assert(param.is_boolean());
            puts("");
        }
        e.set_integer_parameter("quality",73);
        assert(e.get_integer_parameter("quality")==73&&e.get_parameter("quality")=="73");
        e.set_boolean_parameter("lossless",true);
        assert(e.get_boolean_parameter("lossless"));
        e.set_string_parameter("chroma","444");
        assert(e.get_string_parameter("chroma")=="444");
    }
}
int main(int argc,char **argv){
    assert(argc==3);init(argv[1]);
    try{wrappers(argv[2]);}
    catch(const heif::Error &e){fprintf(stderr,"%s\n",e.get_message().c_str());return 1;}
    heif_deinit();
}
