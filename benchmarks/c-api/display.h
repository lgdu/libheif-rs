// SPDX-License-Identifier: LGPL-3.0-or-later
#pragma once
#include "derived.h"

static const heif_content_light_level light={1000,400};
static const heif_mastering_display_colour_volume mastering={
    {35400,8500,6550},{14600,39850,2300},15635,16450,10000000,50
};
static const heif_ambient_viewing_environment ambient={45000,15635,16450};

static void brands(heif_context *ctx) {
    heif_context_set_major_brand(ctx,heif_brand2_mif1);
    heif_context_add_compatible_brand(ctx,TAG("geo1"));
    heif_context_add_compatible_brand(ctx,TAG("geo1"));
    heif_context_set_unif(ctx,1);
}

static void summary(heif_context *ctx,const heif_image_handle *h) {
    heif_content_light_level c={0,0};
    heif_mastering_display_colour_volume m;
    heif_ambient_viewing_environment a={0,0,0};
    memset(&m,0,sizeof m);
    heif_item_id id=heif_image_handle_get_item_id(h);
    uint32_t x=0,y=0;
    int l=heif_image_handle_get_content_light_level(h,&c);
    int v=heif_image_handle_get_mastering_display_colour_volume(h,&m);
    int e=heif_image_handle_get_ambient_viewing_environment(h,&a);
    int r=heif_image_handle_get_pixel_aspect_ratio(h,&x,&y);
    printf("%u %d/%u/%u %d/%u/%u/%u %d/%u %u %d/%u/%u",id,l,c.max_content_light_level,
           c.max_pic_average_light_level,v,m.display_primaries_x[0],m.white_point_y,
           m.max_display_mastering_luminance,e,a.ambient_illumination,
           heif_image_handle_get_nominal_diffuse_white_luminance(h),r,x,y);
    heif_property_id ids[64];
    int n=heif_item_get_properties_of_type(ctx,id,(heif_item_property_type)0,ids,64);
    for(int i=0;i<n;i++) printf(" %08x",(unsigned)heif_item_get_property_type(ctx,id,ids[i]));
    putchar('\n');
}
static void finish(heif_context *ctx,heif_image_handle *h,const char *path) {
    heif_image_handle *again=NULL;
    OK(heif_context_get_image_handle(ctx,heif_image_handle_get_item_id(h),&again));
    summary(ctx,h);
    summary(ctx,again);
    heif_image_handle_release(again);
    OK(heif_context_write_to_file(ctx,path));
}
