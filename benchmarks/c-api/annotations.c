// SPDX-License-Identifier: LGPL-3.0-or-later
#include "author.h"
#include <libheif/heif_regions.h>
#include <libheif/heif_text.h>
#include <libheif/heif_omaf.h>
#include <libheif/heif_entity_groups.h>

static void add(heif_image_handle *h,heif_image *mask) {
    heif_text_item *t=NULL;
    OK(heif_image_handle_add_text_item(h,"text/plain","sample 你好",&t));
    heif_property_id prop=0;
    OK(heif_text_item_set_extended_language(t,"zh-Hans",&prop));
    assert(prop);
    heif_text_item_release(t);
    heif_region_item *r=NULL;
    OK(heif_image_handle_add_region_item(h,32,32,&r));
    heif_region *p=NULL;
    OK(heif_region_item_add_region_point(r,-2,9,&p));
    heif_region_release(p);
    OK(heif_region_item_add_region_rectangle(r,1,2,4,8,NULL));
    OK(heif_region_item_add_region_ellipse(r,7,3,4,2,NULL));
    int32_t path[]={3,4,8,9,1,7,2,1};
    OK(heif_region_item_add_region_polygon(r,path,4,NULL));
    OK(heif_region_item_add_region_polyline(r,path,3,NULL));
    const uint8_t bits[]={0xaa,0x55};
    OK(heif_region_item_add_region_inline_mask_data(r,3,4,4,4,bits,2,NULL));
    OK(heif_region_item_add_region_inline_mask(r,2,3,4,4,mask,NULL));
    heif_region_item_release(r);
}
static heif_image *make(int w,int mono) {
    heif_image *i=NULL;
    OK(heif_image_create(w,w,mono?2:1,mono?0:10,&i));
    OK(heif_image_add_plane(i,mono?0:10,w,w,8));
    int stride;
    uint8_t *p=heif_image_get_plane(i,mono?0:10,&stride);
    fill(p,stride,w,w,mono?1:3);
    if(mono)for(int y=0;y<w;y++)for(int x=0;x<w;x++)p[y*stride+x]=(x+y)%2?255:0;
    return i;
}
static void write_file(heif_context *c,const char *path,int codec,const char *test) {
    heif_encoder *e=NULL;
    OK(heif_context_get_encoder_for_format(c,codec,&e));
    heif_image *i=make(64,0),*m=make(4,1);
    heif_image_handle *h=NULL;
    OK(heif_context_encode_image(c,i,e,NULL,&h));
    heif_item_id id=heif_image_handle_get_item_id(h);
    if(!strcmp(test,"note"))add(h,m);
    if(!strcmp(test,"camera")){
        const uint8_t intr[]={0,0,8,0,0,0,1,0,0,0,0,128,0,0,0,128};
        const uint8_t extr[]={0,0,0,8,0,0,0,0,0x20,0};
        heif_property_id prop;
        OK(heif_item_add_raw_property(c,id,TAG("cmin"),NULL,intr,sizeof intr,0,&prop));
        OK(heif_item_add_raw_property(c,id,TAG("cmex"),NULL,extr,sizeof extr,0,&prop));
    }
    if(!strcmp(test,"ref")){
        heif_image_handle *other=NULL;
        heif_image *mono=make(64,1);
        OK(heif_context_encode_image(c,mono,e,NULL,&other));
        heif_region_item *r=NULL;
        OK(heif_image_handle_add_region_item(h,64,64,&r));
        OK(heif_region_item_add_region_referenced_mask(r,0,1,64,64,heif_image_handle_get_item_id(other),NULL));
        heif_region_item_release(r);
        heif_image_handle_release(other);
        heif_image_release(mono);
    }
    if(!strcmp(test,"tag")){
        heif_image_handle_set_gimi_content_id(h,"itemID");
        heif_image_handle_set_omaf_image_projection(h,heif_omaf_image_projection_cube_map);
    }
    heif_context_set_write_mini_format(c,!strcmp(test,"mini"));
    OK(heif_context_write_to_file(c,path));
    heif_image_handle_release(h);
    heif_image_release(m);
    heif_image_release(i);
    heif_encoder_release(e);
}
static void region(heif_region *v,uint32_t target){
    int32_t x=0,y=0,coords[8]={0};uint32_t w=0,h=0;
    double a=0,b=0,c=0,d=0,xy[8]={0};
    int ty=heif_region_get_type(v);
    switch(ty){
        case 0:OK(heif_region_get_point(v,&x,&y));OK(heif_region_get_point_transformed(v,target,&a,&b));break;
        case 1:OK(heif_region_get_rectangle(v,&x,&y,&w,&h));OK(heif_region_get_rectangle_transformed(v,target,&a,&b,&c,&d));break;
        case 2:OK(heif_region_get_ellipse(v,&x,&y,&w,&h));OK(heif_region_get_ellipse_transformed(v,target,&a,&b,&c,&d));break;
        case 3:
            assert(heif_region_get_polygon_num_points(v)==4);
            OK(heif_region_get_polygon_points(v,coords));OK(heif_region_get_polygon_points_transformed(v,target,xy));break;
        case 6:
            assert(heif_region_get_polyline_num_points(v)==3);
            OK(heif_region_get_polyline_points(v,coords));OK(heif_region_get_polyline_points_transformed(v,target,xy));break;
        case 4:{
            uint32_t id;OK(heif_region_get_referenced_mask_ID(v,&x,&y,&w,&h,&id));printf("mask %u ",id);break;
        }
        case 5:{
            uint8_t bits[2]={0};
            assert(heif_region_get_inline_mask_data_len(v)==2);
            OK(heif_region_get_inline_mask_data(v,&x,&y,&w,&h,bits));
            heif_image *mask=NULL;
            OK(heif_region_get_mask_image(v,&x,&y,&w,&h,&mask));
            int stride;const uint8_t *p=heif_image_get_plane_readonly(mask,heif_channel_Y,&stride);
            assert(p&&stride>=4);
            printf("%02x%02x %u %u ",bits[0],bits[1],p[0],p[stride+1]);
            heif_image_release(mask);break;
        }
        default:abort();
    }
    printf("region %d %d %d %u %u %.3f %.3f %.3f %.3f",ty,x,y,w,h,a,b,c,d);
    for(int j=0;j<8;j++)printf(" %d/%.2f",coords[j],xy[j]);
    puts("");
}
static void inspect(heif_context *c,const char *path,const char *test){
    OK(heif_context_read_from_file(c,path,NULL));
    heif_image_handle *h=NULL;OK(heif_context_get_primary_image_handle(c,&h));
    uint32_t id=heif_image_handle_get_item_id(h),rid=0,tid=0;
#ifdef _WIN32
    // The Windows CRT can put tmpfile() in the root of the system drive.
    FILE *fd=fopen("boxes.tmp","w+b");
#else
    FILE *fd=tmpfile();
#endif
    assert(fd);
    heif_context_debug_dump_boxes_to_file(c,fileno(fd));
    assert(ftell(fd)>0);fclose(fd);
    printf("image %dx%d\n",heif_image_handle_get_width(h),heif_image_handle_get_height(h));
    int nt=heif_image_handle_get_number_of_text_items(h),nr=heif_image_handle_get_number_of_region_items(h);
    if(!strcmp(test,"note"))assert(nt==1&&nr==1);
    if(!strcmp(test,"ref"))assert(nr==1);
    if(nt){
        assert(heif_image_handle_get_list_of_text_item_ids(h,&tid,1)==1);
        heif_text_item *t=NULL;
        OK(heif_context_get_text_item(c,tid,&t));
        assert(heif_text_item_get_id(t)==tid);
        const char *content=heif_text_item_get_content(t);char *lang=NULL;
        OK(heif_text_item_get_property_extended_language(t,&lang));
        assert(content&&lang);
        printf("text %u %s %s\n",tid,lang,content);
        heif_string_release(lang);heif_string_release(content);heif_text_item_release(t);
    }
    if(nr){
        assert(heif_image_handle_get_list_of_region_item_ids(h,&rid,1)==1);
        heif_region_item *r=NULL;OK(heif_context_get_region_item(c,rid,&r));
        assert(heif_region_item_get_id(r)==rid);
        uint32_t w=0,b=0;heif_region_item_get_reference_size(r,&w,&b);
        int n=heif_region_item_get_number_of_regions(r);
        printf("regions %u %u %u %d\n",rid,w,b,n);
        heif_region *list[8]={NULL};
        assert(n>0&&n<=8&&heif_region_item_get_list_of_regions(r,list,n)==n);
        for(int k=0;k<n;k++) region(list[k],id);
        heif_region_release_many((const heif_region *const*)list,n);
        heif_region_item_release(r);
    }
    if(!strcmp(test,"camera")){
        assert(heif_image_handle_has_camera_intrinsic_matrix(h)&&heif_image_handle_has_camera_extrinsic_matrix(h));
        heif_camera_intrinsic_matrix k;
        OK(heif_image_handle_get_camera_intrinsic_matrix(h,&k));
        heif_camera_extrinsic_matrix *m=NULL;OK(heif_image_handle_get_camera_extrinsic_matrix(h,&m));
        double a[9];OK(heif_camera_extrinsic_matrix_get_rotation_matrix(m,a));
        printf("camera %.3f %.3f %.3f %.3f %.3f",k.focal_length_x,k.focal_length_y,k.principal_point_x,k.principal_point_y,k.skew);
        for(int j=0;j<9;j++)printf(" %.6f",a[j]+0.);
        puts("");heif_camera_extrinsic_matrix_release(m);
    }
    if(!strcmp(test,"tag")){
        const char *s=heif_image_handle_get_gimi_content_id(h);
        printf("tag %s %d\n",s?s:"-",heif_image_handle_get_omaf_image_projection(h));
        if(s)heif_string_release(s);
    }
    int ng=0;heif_entity_group *g=heif_context_get_entity_groups(c,0,id,&ng);
    if(ng){
        printf("groups %d %u %08x %u %u\n",ng,g->entity_group_id,g->entity_group_type,g->num_entities,g->entities[0]);
        heif_entity_groups_release(g,ng);
    }
    if(!strcmp(test,"group"))assert(ng==1);
    if(!strcmp(test,"mini")){
        heif_image *img=NULL;OK(heif_decode_image(h,&img,0,1,NULL));
        int stride;const uint8_t *p=heif_image_get_plane_readonly(img,0,&stride);
        assert(p&&stride>=64);printf("mini %u %u\n",p[3],p[63*stride+63]);heif_image_release(img);
    }
    heif_image_handle_release(h);
}
int main(int argc,char **argv){
    assert(argc==6);init(argv[1]);heif_context *c=heif_context_alloc();
    if(!strcmp(argv[2],"write"))write_file(c,argv[3],atoi(argv[4]),argv[5]);
    else inspect(c,argv[3],argv[5]);
    heif_context_free(c);heif_deinit();
}
