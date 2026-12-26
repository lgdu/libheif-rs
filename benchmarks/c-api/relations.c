// SPDX-License-Identifier: LGPL-3.0-or-later
// Same executable and installed libheif headers for both providers.
#define _GNU_SOURCE
#include <libheif/heif.h>
#include <assert.h>
#include <dlfcn.h>
#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>

static void status(heif_error e) {
    printf(" %d/%d", (int)e.code, (int)e.subcode);
}

static void pixels(heif_error e, heif_image *image) {
    status(e);
    if (e.code) return;
    assert(image && heif_image_get_chroma_format(image)==heif_chroma_interleaved_RGBA);
    int w=heif_image_get_primary_width(image), h=heif_image_get_primary_height(image), stride=0;
    const uint8_t *bytes=heif_image_get_plane_readonly(image, heif_channel_interleaved,&stride);
    assert(w>0 && h>0 && bytes && stride>=4*w);
    uint64_t hash=UINT64_C(14695981039346656037);
    for (int y=0; y<h; ++y)
        for (int x=0; x<4*w; ++x)
            hash=(hash^bytes[(size_t)y*stride+x])*UINT64_C(1099511628211);
    printf(" %dx%d/%016" PRIx64,w,h,hash);
    heif_image_release(image);
}

static void depth(const heif_image_handle *h, heif_item_id id) {
    const heif_depth_representation_info *p=NULL;
    int present=heif_image_handle_get_depth_image_representation_info(h,id,&p);
    assert((p!=NULL)==(present!=0));
    printf(" info=%d", present);
    if (p) {
        printf(" v%u/%d/%u/%u",p->version,(int)p->depth_representation_type,
               p->disparity_reference_view,p->depth_nonlinear_representation_model_size);
        if (p->has_z_near) printf(" zn=%a",p->z_near);
        if (p->has_z_far) printf(" zf=%a",p->z_far);
        if (p->has_d_min) printf(" dmin=%a",p->d_min);
        if (p->has_d_max) printf(" dmax=%a",p->d_max);
        heif_depth_representation_info_free(p);
    }
}

static void child(heif_error e, heif_image_handle *h, int check_depth) {
    status(e);
    if (e.code) return;
    assert(h);
    heif_item_id id=heif_image_handle_get_item_id(h);
    printf(" id=%u/%dx%d/%d",id,heif_image_handle_get_width(h),heif_image_handle_get_height(h),
           heif_image_handle_get_luma_bits_per_pixel(h));
    const char *a=NULL,*b=NULL;
    assert(!heif_image_handle_get_auxiliary_type(h,&a).code && a);
    assert(!heif_image_handle_get_auxiliary_type(h,&b).code && b && b!=a && !strcmp(a,b));
    printf(" type=%s",a);
    heif_image_handle_release_auxiliary_type(h,&a);
    heif_image_handle_release_auxiliary_type(h,&a);
    heif_image_handle_free_auxiliary_types(h,&b);
    assert(!a && !b);
    if(check_depth) depth(h,id);
    heif_image *image=NULL;
    e=heif_decode_image(h,&image,heif_colorspace_RGB,heif_chroma_interleaved_RGBA,NULL);
    heif_image_handle_release(h);
    pixels(e,image);
}

static void links(heif_image_handle *h) {
    heif_item_id ids[1024];
    heif_image_handle *ch=NULL;
    int n=heif_image_handle_get_number_of_thumbnails(h);
    printf("thumbnails,%d",n);
    assert(n>=0 && n<=1024);
    assert(heif_image_handle_get_list_of_thumbnail_IDs(h,ids,1)==(n!=0));
    assert(heif_image_handle_get_list_of_thumbnail_IDs(h,ids,n)==n);
    for (int i=0;i<n;i++) {
        ch=NULL;
        heif_error e=heif_image_handle_get_thumbnail(h,ids[i],&ch);
        printf(" %u",ids[i]);
        child(e,ch,0);
    }
    ch=NULL;
    status(heif_image_handle_get_thumbnail(h,0,&ch));
    status(heif_image_handle_get_thumbnail(h,0,NULL));
    putchar('\n');
    printf("auxiliary,%d",heif_image_handle_get_number_of_auxiliary_images(h,0));
    for (int filter=0;filter<=6;filter+=2) {
        n=heif_image_handle_get_number_of_auxiliary_images(h,filter);
        assert(n>=0 && n<=1024);
        assert(heif_image_handle_get_list_of_auxiliary_image_IDs(h,filter,ids,1)==(n!=0));
        assert(heif_image_handle_get_list_of_auxiliary_image_IDs(h,filter,ids,n)==n);
        printf(" f%d=%d",filter,n);
        for (int i=0;i<n;i++) {
            printf(" %u",ids[i]);
            if (!filter) {
                ch=NULL;
                heif_error e=heif_image_handle_get_auxiliary_image_handle(h,ids[i],&ch);
                child(e,ch,0);
            }
        }
    }
    ch=NULL;
    status(heif_image_handle_get_auxiliary_image_handle(h,0,&ch));
    status(heif_image_handle_get_auxiliary_image_handle(h,0,NULL));
    status(heif_image_handle_get_auxiliary_type(h,NULL));
    putchar('\n');
    n=heif_image_handle_get_number_of_depth_images(h);
    assert(n>=0 && n<=1 && n==heif_image_handle_has_depth_image(h));
    printf("depth,%d",n);
    assert(heif_image_handle_get_list_of_depth_image_IDs(h,ids,0)==0);
    assert(heif_image_handle_get_list_of_depth_image_IDs(h,ids,n)==n);
    depth(h,n ? ids[0] : 0);
    if (n) {
        ch=NULL;
        heif_error e=heif_image_handle_get_depth_image_handle(h,ids[0],&ch);
        child(e,ch,1);
    }
    ch=NULL;
    status(heif_image_handle_get_depth_image_handle(h,0,&ch));
    status(heif_image_handle_get_depth_image_handle(h,0,NULL));
    putchar('\n');
}

static void grid(heif_image_handle *h) {
    fputs("grid,",stdout);
    for (int display=0;display<=1;display++) {
        heif_image_tiling t={0};
        heif_error e=heif_image_handle_get_image_tiling(h,display,&t);
        status(e);
        if (e.code) continue;
        printf(" v%d %ux%u %ux%u %ux%u +%u+%u %u",t.version,t.num_columns,t.num_rows,
               t.tile_width,t.tile_height,t.image_width,t.image_height,
               t.left_offset,t.top_offset,t.number_of_extra_dimensions);
        heif_item_id id=0;
        e=heif_image_handle_get_grid_image_tile_id(h,display,0,0,&id);
        status(e);
        if (!e.code) {
            for(uint32_t y=0;y<t.num_rows;y++)
                for(uint32_t x=0;x<t.num_columns;x++) {
                    e=heif_image_handle_get_grid_image_tile_id(h,display,x,y,&id);
                    assert(!e.code);
                    printf(" %u",id);
                }
        }
        status(heif_image_handle_get_grid_image_tile_id(h,display,UINT32_MAX,0,&id));
        // Only grids are decoded in the full public corpus. Synthetic probes
        // also exercise the single-tile path and every valid coordinate.
        int all=getenv("HEIF_RELATIONS_ALL_TILES")!=NULL;
        if (!e.code || all) {
            heif_decoding_options *opt=heif_decoding_options_alloc();
            assert(opt);
            opt->ignore_transformations=!display;
            for(uint32_t y=0;y<t.num_rows;y++)
                for(uint32_t x=0;x<t.num_columns;x++) {
                    if(!all && (x||y) && (x+1!=t.num_columns||y+1!=t.num_rows)) continue;
                    heif_image *tile=NULL;
                    e=heif_image_handle_decode_image_tile(h,&tile,heif_colorspace_RGB,
                             heif_chroma_interleaved_RGBA,opt,x,y);
                    pixels(e,tile);
                }
            heif_image *tile=NULL;
            status(heif_image_handle_decode_image_tile(h,&tile,heif_colorspace_RGB,
                   heif_chroma_interleaved_RGBA,opt,UINT32_MAX,0));
            heif_decoding_options_free(opt);
        }
    }
    putchar('\n');
}

int main(int argc,char **argv) {
    assert(argc==3);
    Dl_info info;
    struct stat a,b;
    assert(dladdr((void*)heif_image_handle_get_thumbnail,&info) &&
           !stat(argv[1],&a) && !stat(info.dli_fname,&b) &&
           a.st_dev==b.st_dev && a.st_ino==b.st_ino);
    assert(!heif_init(NULL).code);
    heif_context *ctx=heif_context_alloc();
    assert(ctx);
    heif_error e=heif_context_read_from_file(ctx,argv[2],NULL);
    heif_image_handle *h=NULL;
    if(!e.code) e=heif_context_get_primary_image_handle(ctx,&h);
    heif_context_free(ctx);
    if (e.code) printf("read,%d/%d\n",(int)e.code,(int)e.subcode);
    else {
        links(h);
        grid(h);
#ifdef TEST_TILE_BACKGROUND
        if (heif_image_handle_has_alpha_channel(h)) {
            heif_decoding_options *opt=heif_decoding_options_alloc();
            heif_color_conversion_options_ext *bg=heif_color_conversion_options_ext_alloc();
            assert(opt && bg);
            opt->color_conversion_options_ext=bg;
            bg->checkerboard_square_size=7;
            bg->background_red=0xabcd;
            bg->secondary_background_blue=0x4567;
            printf("background,");
            for (int checker=0;checker<=1;checker++) {
                bg->alpha_composition_mode=checker ? heif_alpha_composition_mode_checkerboard
                                                   : heif_alpha_composition_mode_solid_color;
                for (int channels=3;channels<=4;channels++) {
                    heif_image *tile=NULL;
                    heif_chroma format=channels==3 ? heif_chroma_interleaved_RGB
                                                   : heif_chroma_interleaved_RGBA;
                    e=heif_image_handle_decode_image_tile(h,&tile,heif_colorspace_RGB,format,opt,0,0);
                    assert(!e.code && tile && heif_image_get_chroma_format(tile)==format);
                    int w=heif_image_get_primary_width(tile),ht=heif_image_get_primary_height(tile);
                    int stride=0;
                    const uint8_t *row=heif_image_get_plane_readonly(tile,heif_channel_interleaved,&stride);
                    assert(w>0 && ht>0 && row && stride>=w*channels);
                    uint64_t hash=UINT64_C(14695981039346656037);
                    for (int y=0;y<ht;y++)
                        for (int x=0;x<w*channels;x++)
                            hash=(hash^row[(size_t)y*stride+x])*UINT64_C(1099511628211);
                    printf(" %016" PRIx64,hash);
                    heif_image_release(tile);
                }
            }
            putchar('\n');
            heif_decoding_options_free(opt);
            heif_color_conversion_options_ext_free(bg);
        }
#endif
        heif_image_handle_release(h);
    }
    heif_deinit();
    return 0;
}
