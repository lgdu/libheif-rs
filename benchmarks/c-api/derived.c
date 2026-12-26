// SPDX-License-Identifier: LGPL-3.0-or-later
#include "derived.h"

static heif_image *picture(int w,int h,int n,unsigned seed) {
    heif_image *img=NULL;
    OK(heif_image_create(w,h,n==1?heif_colorspace_monochrome:heif_colorspace_RGB,
        n==1?heif_chroma_monochrome:n==4?heif_chroma_interleaved_RGBA:heif_chroma_interleaved_RGB,&img));
    heif_channel c=n==1?heif_channel_Y:heif_channel_interleaved;
    OK(heif_image_add_plane(img,c,w,h,8));
    size_t stride;
    uint8_t *pixels=heif_image_get_plane2(img,c,&stride);
    fill(pixels,stride,w,h,n);
    for (int y=0;y<h;y++) for(int x=0;x<w*n;x++) pixels[y*stride+x]+=(uint8_t)(seed*39);
    return img;
}
static heif_item_id encode(heif_context *ctx,heif_encoder *enc,heif_image *img) {
    heif_image_handle *h=NULL;
    OK(heif_context_encode_image(ctx,img,enc,NULL,&h));
    heif_item_id id=heif_image_handle_get_item_id(h);
    heif_image_handle_release(h);
    return id;
}
static heif_item_id identity(heif_context *ctx,heif_item_id input) {
    heif_item_id id=0;
    OK(heif_context_add_item(ctx,"iden",NULL,0,&id));
    const uint8_t ispe[12]={0,0,0,0,0,0,0,64,0,0,0,64};
    const uint8_t pixi[]={0,0,0,0,3,8,8,8};
    OK(heif_item_add_raw_property(ctx,id,TAG("ispe"),NULL,ispe,sizeof ispe,0,NULL));
    OK(heif_item_add_raw_property(ctx,id,TAG("pixi"),NULL,pixi,sizeof pixi,1,NULL));
    OK(heif_context_add_item_reference(ctx,TAG("dimg"),id,input));
    return id;
}
static heif_item_id overlay(heif_context *ctx,heif_item_id first,heif_item_id second,
                            int defaults,int wide) {
    const heif_item_id ids[]={first,second};
    int32_t offsets[]={-5,7,wide?40000:41,-9};
    const uint16_t bg[]={1111,19000,65000,65535};
    heif_image_handle *canvas=NULL;
    OK(heif_context_add_overlay_image(ctx,137,99,2,ids,defaults?NULL:offsets,defaults?NULL:bg,&canvas));
    OK(heif_context_set_primary_image(ctx,canvas));
    heif_item_id id=heif_image_handle_get_item_id(canvas);
    heif_image_handle_release(canvas);
    return id;
}
#define CASE(s) (!strcmp(name,s))
int main(int argc,char **argv) {
    assert(argc==5);
    init(argv[1]);
    const int avif=!strcmp(argv[2],"avif");
    const char *name=argv[3];
    heif_context *ctx=heif_context_alloc();
    heif_encoder *enc=NULL;
    OK(heif_context_get_encoder_for_format(ctx,avif?heif_compression_AV1:heif_compression_HEVC,&enc));
    settings(enc,avif);
    heif_image *tiles[4];
    for(int i=0;i<4;i++) tiles[i]=picture(64,64,CASE("mono")?1:CASE("alpha")?4:3,i);
    heif_image_handle *h=NULL;
    heif_item_id id=0;
    if(CASE("steps") || CASE("rotate") || CASE("reverse") || CASE("reject") || CASE("reuse")) {
        heif_encoding_options *opts=heif_encoding_options_alloc();
        if(CASE("rotate")) opts->image_orientation=heif_orientation_rotate_90_cw;
        OK(heif_context_add_grid_image(ctx,116,98,2,2,CASE("steps")?NULL:opts,&h));
        heif_encoding_options_free(opts);
        id=heif_image_handle_get_item_id(h);
        // An unfinished grid is addressable by primary ID and handle,
        // but the upstream library omits it from the top-level list.
        heif_item_id pending=0,listed=0;
        OK(heif_context_get_primary_image_ID(ctx,&pending));
        assert(pending==id && !heif_context_get_number_of_top_level_images(ctx));
        assert(!heif_context_get_list_of_top_level_image_IDs(ctx,&listed,1));
        assert(!heif_context_is_top_level_image_ID(ctx,id));
        if(CASE("reuse")) {
            heif_image_handle_release(h);
            OK(heif_context_get_primary_image_handle(ctx,&h));
        }
        if(CASE("reject")) {
            heif_context *other=heif_context_alloc();
            assert(heif_context_add_image_tile(other,h,0,0,tiles[0],enc).code);
            heif_context_free(other);
            assert(heif_context_add_image_tile(ctx,h,2,0,tiles[0],enc).code);
            assert(heif_context_write_to_file(ctx,argv[4]).code);
        }
        for(int j=0;j<4;j++) {
            int i=CASE("reverse")?3-j:j;
            OK(heif_context_add_image_tile(ctx,h,i%2,i/2,tiles[i],enc));
            if(j==0 && CASE("reject")) {
                assert(heif_context_add_image_tile(ctx,h,0,0,tiles[0],enc).code);
                heif_image *bad=picture(96,64,3,7);
                assert(heif_context_add_image_tile(ctx,h,1,0,bad,enc).code);
                heif_image_release(bad);
            }
        }
        OK(heif_context_set_primary_image(ctx,h));
    } else if (CASE("overlay") || CASE("default") || CASE("repeat") || CASE("wide") ||
               CASE("nested") || CASE("iden") || CASE("rgba")) {
        heif_item_id a=encode(ctx,enc,tiles[0]),b=a;
        if(CASE("rgba")) {
            heif_image *img=picture(64,64,4,5);
            b=encode(ctx,enc,img);
            heif_image_release(img);
        } else if(!CASE("repeat")) b=encode(ctx,enc,tiles[1]);
        if(CASE("iden")) b=identity(ctx,b);
        id=overlay(ctx,a,b,CASE("default"),CASE("wide"));
        if(CASE("nested")) id=overlay(ctx,id,encode(ctx,enc,tiles[3]),0,0);
    } else if(CASE("gain") || CASE("gain3") || CASE("gain-grid") || CASE("apple")) {
        id=encode(ctx,enc,tiles[0]);
        heif_item_id map;
        if(CASE("gain-grid")) {
            OK(heif_context_encode_grid(ctx,tiles+1,2,1,enc,NULL,&h));
            map=heif_image_handle_get_item_id(h);
        } else {
            heif_image *img=picture(32,32,CASE("gain3")?3:1,4);
            map=encode(ctx,enc,img);
            heif_image_release(img);
        }
        if(CASE("apple")) {
            const uint8_t type[]="\0\0\0\0urn:com:apple:photo:2020:aux:hdrgainmap";
            OK(heif_item_add_raw_property(ctx,map,TAG("auxC"),NULL,type,sizeof type,1,NULL));
            OK(heif_context_add_item_reference(ctx,TAG("auxl"),map,id));
        } else tone_map(ctx,id,map,64,64,CASE("gain3")?3:1);
    } else {
        int cols=CASE("single")?1:2,rows=CASE("single") || CASE("line")?1:2;
        OK(heif_context_encode_grid(ctx,tiles,cols,rows,enc,NULL,&h));
        id=heif_image_handle_get_item_id(h);
        if(CASE("grid-gain")) {
            heif_image *gain=picture(64,64,1,7);
            tone_map(ctx,id,encode(ctx,enc,gain),128,128,1);
            heif_image_release(gain);
        }
        if(CASE("graph")) {
            OK(heif_context_add_exif_metadata(ctx,h,exif,sizeof exif));
            OK(heif_context_add_XMP_metadata(ctx,h,xmp,sizeof xmp-1));
            OK(heif_context_encode_thumbnail(ctx,tiles[2],h,enc,NULL,32,NULL));
        }
        if(CASE("grid-overlay")) id=overlay(ctx,id,encode(ctx,enc,tiles[3]),0,0);
        if(CASE("grid-iden")) id=overlay(ctx,id,identity(ctx,encode(ctx,enc,tiles[3])),0,0);
    }
    if(h) heif_image_handle_release(h);
    for(int i=0;i<4;i++) heif_image_release(tiles[i]);
    heif_encoder_release(enc);
    assert(id);
    printf("%u\n",id);
    OK(heif_context_write_to_file(ctx,argv[4]));
    heif_context_free(ctx);
    heif_deinit();
    return 0;
}
