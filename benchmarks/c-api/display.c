// SPDX-License-Identifier: LGPL-3.0-or-later
#include "display.h"
#define CASE(name) (!strcmp(argv[3],name))

static void attach(heif_image_handle *h) {
    heif_image_handle_set_content_light_level(h,&light);
    heif_image_handle_set_mastering_display_colour_volume(h,&mastering);
    heif_image_handle_set_ambient_viewing_environment(h,&ambient);
    heif_image_handle_set_nominal_diffuse_white_luminance(h,2030000);
    heif_image_handle_set_pixel_aspect_ratio(h,4,3);
}

int main(int argc,char **argv) {
    assert(argc==5 || argc==6);
    init(argv[1]);
    int avif=!strcmp(argv[2],"avif");
    heif_context *ctx=heif_context_alloc();
    heif_image_handle *h=NULL;
    if(argc==6) {
        OK(heif_context_read_from_file(ctx,argv[5],NULL));
        OK(heif_context_get_primary_image_handle(ctx,&h));
    } else {
        if(CASE("early")) brands(ctx);
        heif_encoder *enc=NULL;
        OK(heif_context_get_encoder_for_format(ctx,avif?heif_compression_AV1:heif_compression_HEVC,&enc));
        settings(enc,avif);
        heif_image *i=NULL;
        OK(heif_image_create(72,72,heif_colorspace_RGB,heif_chroma_interleaved_RGB,&i));
        OK(heif_image_add_plane(i,heif_channel_interleaved,72,72,8));
        size_t stride;
        uint8_t *bytes=heif_image_get_plane2(i,heif_channel_interleaved,&stride);
        fill(bytes,stride,72,72,3);
        OK(heif_image_crop(i,2,2,2,2));
        heif_image *area=NULL;
        OK(heif_image_extract_area(i,2,2,64,64,NULL,&area));
        heif_image_release(i);
        if(CASE("grid")){
            heif_image *tiles[]={area,area};
            OK(heif_context_encode_grid(ctx,tiles,2,1,enc,NULL,&h));
        } else {
            OK(heif_context_encode_image(ctx,area,enc,NULL,&h));
            if(CASE("multi")){
                heif_image_handle_set_content_light_level(h,&light);
                OK(heif_context_encode_image(ctx,area,enc,NULL,NULL));
            }
        }
        heif_encoder_release(enc);
        heif_image_release(area);
    }
    if(CASE("early") || CASE("plain")) {
        heif_image_handle_set_content_light_level(h,NULL);
        heif_image_handle_set_mastering_display_colour_volume(h,NULL);
        heif_image_handle_set_ambient_viewing_environment(h,NULL);
    } else if(CASE("brand")) {
        heif_context_set_major_brand(ctx,TAG("test"));
        heif_context_add_compatible_brand(ctx,TAG("geo1"));
        heif_context_set_major_brand(ctx,avif?heif_brand2_avif:heif_brand2_heic);
        heif_context_set_unif(ctx,1);
        heif_context_set_unif(ctx,0);
    } else if(CASE("zero")) {
        heif_content_light_level none={0,0};
        heif_image_handle_set_content_light_level(h,&none);
        heif_image_handle_set_nominal_diffuse_white_luminance(h,0);
        heif_image_handle_set_pixel_aspect_ratio(h,1,1);
    } else if(CASE("multi")) {
        heif_image_handle_set_mastering_display_colour_volume(h,&mastering);
        heif_image_handle_set_pixel_aspect_ratio(h,4,3);
    } else {
        attach(h);
        if(CASE("same")) attach(h);
        if(CASE("repeat")){
            heif_content_light_level other={800,250};
            heif_image_handle_set_content_light_level(h,&other);
            heif_image_handle_set_pixel_aspect_ratio(h,16,9);
        }
        if(CASE("late")||CASE("grid")||CASE("edit")) brands(ctx);
    }
    if(CASE("edit")) {
        summary(ctx,h);
        heif_error result=heif_context_write_to_file(ctx,argv[4]);
        assert(result.code==4 && result.subcode==0);
        printf("rewrite,%d/%d\n",result.code,result.subcode);
    } else finish(ctx,h,argv[4]);
    heif_image_handle_release(h);
    heif_context_free(ctx);
    heif_deinit();
}
