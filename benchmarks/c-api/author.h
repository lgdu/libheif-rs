// SPDX-License-Identifier: LGPL-3.0-or-later
#pragma once
#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif
#include <assert.h>
#include <dlfcn.h>
#include <libheif/heif.h>
#include <libheif/heif_items.h>
#include <libheif/heif_properties.h>
#include <libheif/heif_tai_timestamps.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>

#define OK(expr) do { heif_error rc_ = (expr); if (rc_.code) { \
    fprintf(stderr, "%d %s: %d/%d %s\n", __LINE__, #expr, rc_.code, rc_.subcode, rc_.message); exit(2); } } while (0)
#define TAG(s) heif_fourcc((s)[0],(s)[1],(s)[2],(s)[3])

static const uint8_t exif[] = {'E','x','i','f',0,0,'I','I',42,0,8,0,0,0,0,0,0,0,0,0};
static const char xmp[] = "<x:xmpmeta xmlns:x='adobe:ns:meta/'/>";
static const uint8_t blob[] = {0,1,2,0,254,255,0};
static const char uri[] = "urn:example:libheif:fixture";
static void init(const char *path) {
    Dl_info info;
    struct stat a,b;
    assert(dladdr((void*)heif_context_encode_thumbnail, &info));
    assert(!stat(info.dli_fname,&a) && !stat(path,&b) && a.st_dev==b.st_dev && a.st_ino==b.st_ino);
    OK(heif_init(NULL));
}
static void fill(uint8_t *p,size_t stride,int w,int h,int channels) {
    assert(p && stride>=(size_t)(w*channels));
    for (int y=0;y<h;y++) for (int x=0;x<w;x++) for (int c=0;c<channels;c++)
        p[y*stride+x*channels+c]=(uint8_t)(x*(3+c)+y*(7-c)+19*c);
}

// No dedicated auxiliary-image setters exist in the 1.23.7 ABI.
static inline void auxiliary(heif_context *ctx,heif_item_id child,heif_item_id parent,int avif,int depth) {
    uint8_t property[100]={0};
    const char *type=depth ? (avif ? "urn:mpeg:mpegB:cicp:systems:auxiliary:depth" :
                                      "urn:mpeg:hevc:2015:auxid:2") : "urn:example:aux:test";
    strcpy((char*)property+4,type);
    heif_property_id id=0;
    OK(heif_item_add_raw_property(ctx,child,TAG("auxC"),NULL,property,5+strlen(type),1,&id));
    assert(id>0);
    OK(heif_context_add_item_reference(ctx,TAG("auxl"),child,parent));
}

static inline void properties(heif_context *ctx,heif_item_id id) {
    heif_property_user_description u={1,"zh-CN","相机","镜头测试","one,two"};
    heif_property_id ids[6]={0};
    OK(heif_item_add_property_user_description(ctx,id,&u,&ids[0]));
    OK(heif_item_set_property_extended_language(ctx,id,"zh-Hans-CN",&ids[1]));
    const uint8_t uuid[16]={1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16};
    OK(heif_item_add_raw_property(ctx,id,TAG("uuid"),uuid,blob,sizeof blob,0,&ids[2]));
    OK(heif_item_add_raw_property(ctx,id,TAG("test"),NULL,blob,sizeof blob,0,&ids[3]));
    heif_tai_clock_info *clock=heif_tai_clock_info_alloc();
    clock->time_uncertainty=123; clock->clock_resolution=456; clock->clock_drift_rate=-12; clock->clock_type=2;
    OK(heif_item_set_property_tai_clock_info(ctx,id,clock,&ids[4]));
    heif_tai_clock_info_release(clock);
    heif_tai_timestamp_packet *stamp=heif_tai_timestamp_packet_alloc();
    stamp->tai_timestamp=UINT64_C(0x123456789abcdef0);
    stamp->synchronization_state=1; stamp->timestamp_is_modified=1;
    OK(heif_item_set_property_tai_timestamp(ctx,id,stamp,&ids[5]));
    heif_tai_timestamp_packet_release(stamp);
    for (unsigned i=0;i<6;i++) { assert(ids[i]); printf(" %u",ids[i]); }
    puts("");
}
