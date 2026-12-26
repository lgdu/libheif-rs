// SPDX-License-Identifier: LGPL-3.0-or-later
#include "author.h"
#include <libheif/heif_cxx.h>

static heif::Image picture(int w,int h,int n) {
    heif::Image image;
    image.create(w,h,n==1 ? heif_colorspace_monochrome : heif_colorspace_RGB,
                 n==1 ? heif_chroma_monochrome : heif_chroma_interleaved_RGB);
    auto channel=n==1 ? heif_channel_Y : heif_channel_interleaved;
    image.add_plane(channel,w,h,8);
    size_t stride;
    auto p=image.get_plane2(channel,&stride);
    fill(p,stride,w,h,n);
    return image;
}

int main(int argc,char **argv) {
    assert(argc==5);
    init(argv[1]);
    try {
        bool avif=!strcmp(argv[2],"avif");
        const std::string name=argv[3];
        heif::Context ctx;
        heif::Encoder enc(avif ? heif_compression_AV1 : heif_compression_HEVC);
        if(avif) {
            enc.set_integer_parameter("speed",6);
            enc.set_integer_parameter("threads",1);
        } else {
            enc.set_parameter("preset","fast");
            enc.set_parameter("x265:pools","none");
            enc.set_parameter("x265:frame-threads","1");
        }
        auto image=picture(128,96,3);
        auto master=ctx.encode_image(image,enc);
        heif::Context::EncodingOptions opts;
        if(name=="cover") {
            ctx.add_exif_metadata(master,exif,sizeof exif);
            ctx.add_XMP_metadata(master,xmp,sizeof xmp-1);
            assert(ctx.encode_thumbnail(image,master,enc,opts,128).empty());
            auto thumb=ctx.encode_thumbnail(image,master,enc,opts,65);
            assert(!thumb.empty() && thumb.get_width()==64 && thumb.get_height()==48);
            auto manual=ctx.encode_image(image.scale_image(48,32),enc);
            ctx.assign_thumbnail(manual,master);
            ctx.write_to_file(argv[4]);
        } else {
            // 1.23.7 exposes raw properties and generic references only
            // through C. Use the owner context of the latest encoded handle.
            auto aux=ctx.encode_image(picture(64,48,3),enc);
            auto depth=ctx.encode_image(picture(64,48,1),enc);
            auto raw=heif_image_handle_get_context(depth.get_raw_image_handle());
            auto id=heif_image_handle_get_item_id(master.get_raw_image_handle());
            properties(raw,id);
            auxiliary(raw,heif_image_handle_get_item_id(aux.get_raw_image_handle()),id,avif,0);
            auxiliary(raw,heif_image_handle_get_item_id(depth.get_raw_image_handle()),id,avif,1);
            OK(heif_context_write_to_file(raw,argv[4]));
            heif_context_free(raw);
        }
    } catch (const heif::Error &e) {
        fprintf(stderr,"%d/%d\n",e.get_code(),e.get_subcode());
        return 2;
    }
    heif_deinit();
}
