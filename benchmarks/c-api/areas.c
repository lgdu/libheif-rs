// SPDX-License-Identifier: LGPL-3.0-or-later
// Compiled once with libheif 1.23.7. Hash only visible samples, never row padding.
#define _GNU_SOURCE
#include <assert.h>
#include <dlfcn.h>
#include <inttypes.h>
#include <libheif/heif.h>
#include <libheif/heif_properties.h>
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>

struct layout {const char *name; int cs,chroma,bits,alpha;};
static const struct layout layouts[]={
    {"mono",2,0,8,0},{"y10a",2,0,10,1},{"420",0,1,8,0},{"420a",0,1,10,1},
    {"422",0,2,8,0},{"422a",0,2,12,1},{"444",0,3,12,0},{"planar",1,3,10,1},
    {"rgb",1,10,8,0},{"rgba",1,11,8,0},{"rgb-be",1,12,10,0},{"rgba-be",1,13,12,0},
    {"rgb-le",1,14,12,0},{"rgba-le",1,15,10,0}
};
static const struct area {const char *name; int crop,x,y,w,h;} cases[]={
    {"aligned",1,2,2,3,1},{"odd-x",1,1,2,2,1},{"odd-y",1,2,1,3,2},
    {"one",1,8,6,0,0},{"full",1,0,0,0,0},{"negative",1,-1,0,0,0},
    {"empty",1,4,2,5,0},{"large",1,INT32_MAX,0,2,1},
    {"inside",0,2,2,4,3},{"odd",0,1,1,4,4},{"pad",0,6,4,9,7},
    {"corner",0,8,6,2,2},{"outside",0,9,0,1,2},{"limit",0,0,0,7,5},
    {"partial",0,0,0,10,8},{"zero",0,0,0,0,5}
};
#define OK(expr) assert((expr).code==0)
static heif_image *picture(struct layout fmt) {
    heif_image *i=NULL;
    OK(heif_image_create(9,7,fmt.cs,fmt.chroma,&i));
    for (int ch=0;ch<=10;ch++) {
        if (!((fmt.cs==0 && ch<3) || (fmt.cs==2 && !ch) ||
              (fmt.cs==1 && (fmt.chroma==3 ? ch>=3 && ch<=5 : ch==10)) ||
              (ch==6 && fmt.alpha))) continue;
        int cb=ch==1 || ch==2, w=cb && fmt.chroma<3?5:9, h=cb && fmt.chroma==1?4:7;
        OK(heif_image_add_plane(i,ch,w,h,fmt.bits));
        int stride,step=heif_image_get_bits_per_pixel(i,ch)/8;
        uint8_t *p=heif_image_get_plane(i,ch,&stride);
        assert(p && stride>=w*step);
        for (int y=0;y<h;y++) for (int x=0;x<w*step;x++)
            p[y*stride+x]=(uint8_t)(x*7+y*17+ch*13+3);
    }
    if(fmt.alpha || fmt.chroma==11 || fmt.chroma==13 || fmt.chroma==15)
        heif_image_set_premultiplied_alpha(i,1);
    heif_content_light_level l={1000,400};
    heif_image_set_content_light_level(i,&l);
    heif_image_set_pixel_aspect_ratio(i,4,3);
    heif_color_profile_nclx *n=heif_nclx_color_profile_alloc();
    n->color_primaries=9;n->transfer_characteristics=16;n->matrix_coefficients=9;
    OK(heif_image_set_nclx_color_profile(i,n));
    heif_nclx_color_profile_free(n);
    return i;
}

static uint64_t digest(const heif_image *i) {
    uint64_t hash=UINT64_C(14695981039346656037);
    for(int ch=0;ch<=10;ch++) if(heif_image_has_channel(i,ch)) {
        int stride,w=heif_image_get_width(i,ch),h=heif_image_get_height(i,ch);
        const uint8_t *p=heif_image_get_plane_readonly(i,ch,&stride);
        int step=heif_image_get_bits_per_pixel(i,ch)/8;
        assert(p && w>0 && h>0 && stride>=w*step);
        for(int y=0;y<h;y++) for(int x=0;x<w*step;x++)
            hash=(hash^p[y*stride+x])*UINT64_C(1099511628211);
    }
    return hash;
}

// Apply both operations to the same decoded planes. Keep the requested
// window small even for a multi-megapixel primary.
static void primary(const char *path) {
    heif_context *ctx=heif_context_alloc();
    heif_image_handle *h=NULL;
    heif_image *i=NULL, *part=NULL;
    assert(ctx);
    heif_error e=heif_context_read_from_file(ctx,path,NULL);
    if(!e.code) e=heif_context_get_primary_image_handle(ctx,&h);
    if(!e.code) e=heif_decode_image(h,&i,heif_colorspace_undefined,heif_chroma_undefined,NULL);
    if(e.code) printf("%d/%d,,,,,,\n",e.code,e.subcode);
    else {
        int w=heif_image_get_primary_width(i), height=heif_image_get_primary_height(i);
        assert(w>0 && height>0);
        int x=w>9?1:0, y=height>9?1:0;
        int width=w>9?8:w, rows=height>9?8:height;
        OK(heif_image_extract_area(i,x,y,width,rows,NULL,&part));
        OK(heif_image_crop(i,x,w-width-x,y,height-rows-y));
        assert(heif_image_get_primary_width(i)==width && heif_image_get_primary_height(i)==rows);
        assert(heif_image_get_primary_width(part)==width && heif_image_get_primary_height(part)==rows);
        printf("0/0,%d+%d,%dx%d,%d,%016" PRIx64 ",%d,%016" PRIx64 "\n",x,y,width,rows,
               heif_image_get_chroma_format(part),digest(part),heif_image_get_chroma_format(i),digest(i));
    }
    if(part) heif_image_release(part);
    if(i) heif_image_release(i);
    if(h) heif_image_handle_release(h);
    heif_context_free(ctx);
}

int main(int argc,char **argv) {
    Dl_info info;
    struct stat a,b;
    assert(argc>=2 && dladdr((void*)heif_image_extract_area,&info));
    assert(!stat(info.dli_fname,&a) && !stat(argv[1],&b) && a.st_dev==b.st_dev && a.st_ino==b.st_ino);
    OK(heif_init(NULL));
    if(argc>2) {
        for(int k=2;k<argc;k++) primary(argv[k]);
        heif_deinit();
        return 0;
    }
    printf("input,operation,case,status,size,chroma,premultiplied,clli,pasp,transfer,pixels\n");
    for(size_t f=0;f<sizeof layouts/sizeof *layouts;f++) {
        for(size_t j=0;j<sizeof cases/sizeof *cases;j++) {
            const struct area *c=&cases[j];
            heif_image *i=picture(layouts[f]), *dst=NULL;
            uint64_t original=digest(i);
            heif_error e;
            if(c->crop) e=heif_image_crop(i,c->x,c->w,c->y,c->h);
            else {
                heif_security_limits limits=*heif_get_global_security_limits();
                if(!strcmp(c->name,"limit")) limits.max_memory_block_size=12;
                e=heif_image_extract_area(i,c->x,c->y,c->w,c->h,&limits,&dst);
                assert((!dst)==(e.code!=0));
                assert(digest(i)==original);
                if(dst) {heif_image_release(i);i=dst;}
            }
            if(e.code) assert(digest(i)==original);
            heif_color_profile_nclx *n=NULL;
            heif_image_get_nclx_color_profile(i,&n);
            heif_content_light_level l={0};
            heif_image_get_content_light_level(i,&l);
            uint32_t x,y;
            heif_image_get_pixel_aspect_ratio(i,&x,&y);
            printf("%s,%s,%s,%d/%d,%dx%d,%d,%d,%u,%u/%u,%d,%016" PRIx64 "\n",layouts[f].name,
                   c->crop?"crop":"extract",c->name,e.code,e.subcode,heif_image_get_primary_width(i),
                   heif_image_get_primary_height(i),heif_image_get_chroma_format(i),
                   heif_image_is_premultiplied_alpha(i),l.max_content_light_level,x,y,
                   n?(int)n->transfer_characteristics:-1,digest(i));
            if(n) heif_nclx_color_profile_free(n);
            heif_image_release(i);
        }
    }
    heif_deinit();
}
