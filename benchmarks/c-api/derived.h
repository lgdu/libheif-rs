// SPDX-License-Identifier: LGPL-3.0-or-later
#include "author.h"
#include <libheif/heif_tiling.h>

static inline void settings(heif_encoder *enc,int avif) {
    if(avif) {
        OK(heif_encoder_set_parameter(enc,"speed","6"));
        OK(heif_encoder_set_parameter(enc,"threads","1"));
    } else {
        OK(heif_encoder_set_parameter(enc,"preset","fast"));
        OK(heif_encoder_set_parameter(enc,"x265:pools","none"));
        OK(heif_encoder_set_parameter(enc,"x265:frame-threads","1"));
    }
}

// ISO 21496-1 version 0. Use a common gain or three different gain maxima.
static inline void tone_map(heif_context *ctx,heif_item_id base,heif_item_id gain,
                            int width,int height,int channels) {
    uint8_t packet[142]={0};
    packet[5]=channels==3 ? 192 : 64;
    for (int i=0;i<2+5*channels;i++) {
        packet[6+8*i+7]=1;
        if(i==1) packet[6+8*i+3]=3;
        if(i>=2 && (i-2)%5==1) packet[6+8*i+3]=(uint8_t)(1+(i-2)/5);
        if(i>=2 && (i-2)%5==2) packet[6+8*i+3]=1;
    }
    heif_item_id id=0;
    OK(heif_context_add_item(ctx,"tmap",packet,22+40*channels,&id));
    const uint8_t ispe[12]={0,0,0,0,0,0,0,(uint8_t)width,0,0,0,(uint8_t)height};
    const uint8_t pixi[]={0,0,0,0,3,10,10,10};
    const uint8_t nclx[]={'n','c','l','x',0,1,0,16,0,1,128};
    OK(heif_item_add_raw_property(ctx,id,TAG("ispe"),NULL,ispe,sizeof ispe,0,NULL));
    OK(heif_item_add_raw_property(ctx,id,TAG("pixi"),NULL,pixi,sizeof pixi,1,NULL));
    OK(heif_item_add_raw_property(ctx,id,TAG("colr"),NULL,nclx,sizeof nclx,0,NULL));
    const heif_item_id pair[]={base,gain};
    OK(heif_context_add_item_references(ctx,TAG("dimg"),id,pair,2));
}
