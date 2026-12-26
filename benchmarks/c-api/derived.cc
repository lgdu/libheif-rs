// SPDX-License-Identifier: LGPL-3.0-or-later
#include "derived.h"
#include <libheif/heif_cxx.h>
#include <memory>

static heif::Image picture(int n) {
    heif::Image image;
    image.create(64,64,n==1?heif_colorspace_monochrome:heif_colorspace_RGB,
                 n==1?heif_chroma_monochrome:heif_chroma_interleaved_RGB);
    auto channel=n==1?heif_channel_Y:heif_channel_interleaved;
    image.add_plane(channel,64,64,8);
    size_t stride;
    auto pixels=image.get_plane2(channel,&stride);
    fill(pixels,stride,64,64,n);
    return image;
}

using Context=std::unique_ptr<heif_context,decltype(&heif_context_free)>;

// heif_cxx.h has no Grid, overlay or tone-map writer. Use the stable C
// entry points for those operations and the public C++ ownership wrappers.
static void grid(bool avif, bool steps, const char *path) {
    Context ctx(heif_context_alloc(),heif_context_free);
    heif_encoder *enc=nullptr;
    OK(heif_context_get_encoder_for_format(ctx.get(),avif?heif_compression_AV1:heif_compression_HEVC,&enc));
    settings(enc,avif);
    heif_image *img=nullptr;
    OK(heif_image_create(64,64,heif_colorspace_RGB,heif_chroma_interleaved_RGB,&img));
    OK(heif_image_add_plane(img,heif_channel_interleaved,64,64,8));
    size_t stride;
    auto pixels=heif_image_get_plane2(img,heif_channel_interleaved,&stride);
    fill(pixels,stride,64,64,3);
    heif_image_handle *handle=nullptr;
    if(steps) {
        OK(heif_context_add_grid_image(ctx.get(),120,64,2,1,nullptr,&handle));
        for(int i=1;i>=0;i--) OK(heif_context_add_image_tile(ctx.get(),handle,i,0,img,enc));
    } else {
        heif_image *tiles[]={img,img};
        OK(heif_context_encode_grid(ctx.get(),tiles,2,1,enc,nullptr,&handle));
    }
    heif::ImageHandle owner(handle);
    heif_image_release(img);
    heif_encoder_release(enc);
    ctx.reset();
    Context retained(heif_image_handle_get_context(owner.get_raw_image_handle()),heif_context_free);
    assert(retained);
    printf("%u\n",heif_image_handle_get_item_id(owner.get_raw_image_handle()));
    OK(heif_context_write_to_file(retained.get(),path));
}

static void layers(bool avif,bool gain,const char *path) {
    heif::Context ctx;
    heif::Encoder enc(avif?heif_compression_AV1:heif_compression_HEVC);
    if(avif) {
        enc.set_integer_parameter("speed",6);
        enc.set_integer_parameter("threads",1);
    } else {
        enc.set_parameter("preset","fast");
        enc.set_parameter("x265:pools","none");
        enc.set_parameter("x265:frame-threads","1");
    }
    auto base=ctx.encode_image(picture(3),enc);
    auto second=ctx.encode_image(picture(gain?1:3),enc);
    Context raw(heif_image_handle_get_context(second.get_raw_image_handle()),heif_context_free);
    heif_item_id ids[]={heif_image_handle_get_item_id(base.get_raw_image_handle()),
                        heif_image_handle_get_item_id(second.get_raw_image_handle())};
    if(gain) {
        tone_map(raw.get(),ids[0],ids[1],64,64,1);
        printf("%u\n",ids[0]);
    } else {
        int32_t pos[]={0,0,64,0};
        heif_image_handle *handle=nullptr;
        OK(heif_context_add_overlay_image(raw.get(),128,64,2,ids,pos,nullptr,&handle));
        heif::ImageHandle owner(handle);
        OK(heif_context_set_primary_image(raw.get(),owner.get_raw_image_handle()));
        printf("%u\n",heif_image_handle_get_item_id(handle));
    }
    OK(heif_context_write_to_file(raw.get(),path));
}

int main(int argc,char **argv) {
    assert(argc==5);
    init(argv[1]);
    try {
        const bool avif=!strcmp(argv[2],"avif");
        const std::string name=argv[3];
        if(name=="cpp-full" || name=="cpp-steps") grid(avif,name=="cpp-steps",argv[4]);
        else layers(avif,name=="cpp-gain",argv[4]);
    } catch(const heif::Error &e) {
        fprintf(stderr,"%d/%d\n",e.get_code(),e.get_subcode());
        return 2;
    }
    heif_deinit();
}
