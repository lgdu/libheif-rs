// SPDX-License-Identifier: LGPL-3.0-or-later
#include "author.h"

static heif_image *picture(int w,int h,int n) {
    heif_image *img=NULL;
    OK(heif_image_create(w,h,n==1 ? heif_colorspace_monochrome : heif_colorspace_RGB,
        n==1 ? heif_chroma_monochrome : n==4 ? heif_chroma_interleaved_RGBA : heif_chroma_interleaved_RGB,&img));
    heif_channel c=n==1 ? heif_channel_Y : heif_channel_interleaved;
    OK(heif_image_add_plane(img,c,w,h,8));
    size_t stride;
    uint8_t *p=heif_image_get_plane2(img,c,&stride);
    fill(p,stride,w,h,n);
    return img;
}

static heif_image_handle *extra(heif_context *ctx,heif_encoder *enc,int n) {
    heif_image *img=picture(64,48,n);
    heif_image_handle *handle=NULL;
    OK(heif_context_encode_image(ctx,img,enc,NULL,&handle));
    heif_image_release(img);
    return handle;
}

static void items(heif_context *ctx,heif_item_id master) {
    heif_item_id id=0;
    OK(heif_context_add_item(ctx,"abcd",blob,sizeof blob,&id));
    OK(heif_item_set_item_name(ctx,id,"binary"));
    OK(heif_context_add_item_reference(ctx,TAG("cdsc"),id,master));
    OK(heif_context_add_mime_item(ctx,"application/octet-stream",heif_metadata_compression_auto,blob,sizeof blob,&id));
    OK(heif_item_set_property_extended_language(ctx,id,"en-GB",NULL));
    OK(heif_context_add_item_reference(ctx,TAG("cdsc"),id,master));
    OK(heif_context_add_uri_item(ctx,uri,blob,sizeof blob,&id));
    OK(heif_context_add_item_reference(ctx,TAG("cdsc"),id,master));
    OK(heif_context_add_item(ctx,"zzzz",blob,sizeof blob,NULL));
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
    if(avif) {
        OK(heif_encoder_set_parameter(enc,"speed","6"));
        OK(heif_encoder_set_parameter(enc,"threads","1"));
    } else {
        OK(heif_encoder_set_parameter(enc,"preset","fast"));
        OK(heif_encoder_set_parameter(enc,"x265:pools","none"));
        OK(heif_encoder_set_parameter(enc,"x265:frame-threads","1"));
    }
    int portrait=CASE("portrait");
    heif_image *image=picture(portrait?96:128,portrait?128:96,CASE("alpha")?4:3);
    heif_image_handle *main=NULL,*child=NULL;
    OK(heif_context_encode_image(ctx,image,enc,NULL,&main));
    heif_item_id master=heif_image_handle_get_item_id(main),id=0;
    int mixed=CASE("mixed");
    if (CASE("errors")) {
        heif_error failures[] = {
            heif_context_add_item(ctx,"bad",blob,sizeof blob,NULL),
            heif_context_add_item(ctx,"data",blob,-1,NULL),
            heif_context_add_mime_item(ctx,NULL,heif_metadata_compression_off,blob,sizeof blob,NULL),
            heif_context_add_uri_item(ctx,uri,NULL,2,NULL),
            heif_context_add_precompressed_mime_item(ctx,"text/plain",NULL,blob,sizeof blob,NULL),
            heif_context_add_generic_metadata(ctx,main,blob,sizeof blob,"xx",NULL),
            heif_item_set_item_name(ctx,987,"missing"),
            heif_item_add_raw_property(ctx,master,TAG("uuid"),NULL,blob,sizeof blob,0,NULL),
            heif_item_add_property_user_description(ctx,master,NULL,NULL),
            heif_item_set_property_extended_language(ctx,master,NULL,NULL),
            heif_item_set_property_tai_clock_info(ctx,master,NULL,NULL)
        };
        for (size_t i=0;i<sizeof failures/sizeof *failures;i++) {
            assert(failures[i].code);
            printf(" %d/%d",failures[i].code,failures[i].subcode);
        }
        puts("");
        OK(heif_context_add_generic_metadata(ctx,main,blob,sizeof blob,"ctrl",NULL));
    }
    if (CASE("rollback")) {
        // Rust deliberately rejects invalid edits which libheif can defer
        // until the next read. All these calls must leave the item table intact.
        int before=heif_context_get_number_of_items(ctx);
        assert(heif_context_add_item_reference(ctx,TAG("auxl"),master,master).code);
        assert(heif_context_add_item_reference(ctx,TAG("thmb"),987,master).code);
        assert(heif_context_add_item_references(ctx,TAG("cdsc"),master,NULL,-1).code);
        assert(heif_context_add_exif_metadata(ctx,main,blob,sizeof blob).code);
        assert(heif_context_add_XMP_metadata2(ctx,main,xmp,sizeof xmp-1,heif_metadata_compression_deflate).code);
        assert(heif_item_add_raw_property(ctx,master,TAG("auxC"),NULL,blob,sizeof blob,1,NULL).code);
        heif_context *foreign=heif_context_alloc();
        heif_image_handle *other=extra(foreign,enc,3);
        assert(heif_context_assign_thumbnail(ctx,other,main).code);
        assert(heif_context_add_XMP_metadata(ctx,other,xmp,sizeof xmp-1).code);
        heif_image_handle_release(other);
        heif_context_free(foreign);
        assert(before==heif_context_get_number_of_items(ctx));
        OK(heif_context_add_generic_metadata(ctx,main,blob,sizeof blob,"ctrl",NULL));
    }
    if(CASE("metadata")||mixed) {
        OK(heif_context_add_exif_metadata(ctx,main,exif,sizeof exif));
        OK(heif_context_add_XMP_metadata(ctx,main,xmp,sizeof xmp-1));
        OK(heif_context_add_XMP_metadata2(ctx,main,xmp,sizeof xmp-1,heif_metadata_compression_auto));
        OK(heif_context_add_generic_metadata(ctx,main,blob,sizeof blob,"itst",NULL));
        OK(heif_context_add_generic_metadata(ctx,main,blob,sizeof blob,"mime","application/octet-stream"));
    }
    if(CASE("auto")||portrait||CASE("alpha")||mixed) {
        OK(heif_context_encode_thumbnail(ctx,image,main,enc,NULL,128,&child));
        assert(!child);
        OK(heif_context_encode_thumbnail(ctx,image,main,enc,NULL,65,&child));
        assert(child);
        printf("thumb %u\n",heif_image_handle_get_item_id(child));
        heif_image_handle_release(child);
        if(!mixed) OK(heif_context_encode_thumbnail(ctx,image,main,enc,NULL,48,NULL));
    }
    if(CASE("assigned")) {
        heif_image *scaled=NULL;
        OK(heif_image_scale_image(image,&scaled,64,48,NULL));
        OK(heif_context_encode_image(ctx,scaled,enc,NULL,&child));
        OK(heif_context_assign_thumbnail(ctx,child,main));
        heif_image_release(scaled);
        heif_image_handle_release(child);
    }
    if(CASE("properties")||mixed) {
        OK(heif_item_set_item_name(ctx,master,"primary"));
        properties(ctx,master);
    }
    if(CASE("items")||mixed) items(ctx,master);
    if(CASE("uri")) {
        OK(heif_context_add_generic_uri_metadata(ctx,main,blob,sizeof blob,uri,&id));
        assert(id==master+1);
    }
    if(CASE("compressed")) {
        const uint8_t raw[]={0x4b,0x4c,0x4a,0x06,0x00};
        OK(heif_context_add_precompressed_mime_item(ctx,"text/plain","deflate",raw,sizeof raw,&id));
        OK(heif_context_add_item_reference(ctx,TAG("cdsc"),id,master));
    }
    if(CASE("aux")||mixed) {
        child=extra(ctx,enc,3);
        auxiliary(ctx,heif_image_handle_get_item_id(child),master,avif,0);
        heif_image_handle_release(child);
    }
    if(CASE("depth")||mixed) {
        child=extra(ctx,enc,1);
        auxiliary(ctx,heif_image_handle_get_item_id(child),master,avif,1);
        heif_image_handle_release(child);
    }
    if(CASE("group")||mixed) {
        child=extra(ctx,enc,4);
        heif_item_id other=heif_image_handle_get_item_id(child);
        OK(heif_context_add_item(ctx,"btst",blob,sizeof blob,&id));
        const heif_item_id targets[]={other,master};
        OK(heif_context_add_item_references(ctx,TAG("cdsc"),id,targets,2));
        if(!mixed) OK(heif_context_set_primary_image(ctx,child));
        heif_image_handle_release(child);
    }
    heif_image_release(image);
    heif_image_handle_release(main);
    heif_encoder_release(enc);
    OK(heif_context_write_to_file(ctx,argv[4]));
    heif_context_free(ctx);
    heif_deinit();
    return 0;
}
