// SPDX-License-Identifier: LGPL-3.0-or-later
#include "author.h"
#include <libheif/heif_components.h>
#include <libheif/heif_uncompressed.h>
static void accessors(void){
    heif_image *img=NULL;
    OK(heif_image_create(8,8,heif_colorspace_custom,0,&img));
    uint32_t id;
    OK(heif_image_add_component(img,8,8,4,0,8,&id));
    assert(id==1);
    size_t a,b;
    uint8_t *p=heif_image_get_component(img,id,&a);
    assert(p&&a>=8);
    fill(p,a,8,8,1);
    assert(heif_image_get_component_readonly(img,id,&b)[a+2]==13&&a==b);
    OK(heif_image_set_gimi_component_content_id(img,id,"red"));
#define T(name,ty,format,bits) do { \
    OK(heif_image_add_component(img,8,8,4,format,bits,&id)); \
    ty *dst=heif_image_get_component_##name(img,id,&a); \
    assert(dst&&a>=8); \
    memset(dst+2*a+3,0x55,sizeof(ty)); \
    const ty *src=heif_image_get_component_##name##_readonly(img,id,&b); \
    assert(src==dst&&a==b&&((const uint8_t *)(src+2*b+3))[0]==0x55); \
    }while(0)
    T(uint16,uint16_t,0,16);
    T(uint32,uint32_t,0,32);
    T(uint64,uint64_t,0,64);
    T(int8,int8_t,3,8);
    T(int16,int16_t,3,16);
    T(int32,int32_t,3,32);
    T(int64,int64_t,3,64);
    T(float32,float,1,32);
    T(float64,double,1,64);
    T(complex32,heif_complex32,2,64);
    T(complex64,heif_complex64,2,128);
    uint32_t ids[16];
    assert(heif_image_get_number_of_used_components(img)==12);
    heif_image_get_used_component_ids(img,ids);
    for(int j=0;j<12;j++){
        id=ids[j];
        printf("component %u %u %u %d %u %d %d\n",id,heif_image_get_component_width(img,id),
               heif_image_get_component_height(img,id),heif_image_get_component_channel(img,id),
               heif_image_get_component_type(img,id),heif_image_get_component_datatype(img,id),
               heif_image_get_component_bits_per_pixel(img,id));
    }
    heif_image_release(img);
}
static void sensors(void){
    heif_image *img=NULL;
    OK(heif_image_create(8,8,heif_colorspace_filter_array,0,&img));
    uint32_t id,r,g,b;
    OK(heif_image_add_component(img,8,8,11,0,8,&id));
    OK(heif_image_add_bayer_component(img,4,&r));
    OK(heif_image_add_bayer_component(img,5,&g));
    OK(heif_image_add_bayer_component(img,6,&b));
    heif_bayer_pattern_pixel map[]={{r,1},{g,1.25f},{g,1.25f},{b,2}},out[4];
    OK(heif_image_set_bayer_pattern(img,id,2,2,map));
    uint16_t w,h;
    assert(heif_image_get_bayer_pattern_size(img,id,&w,&h)&&w==2&&h==2);
    OK(heif_image_get_bayer_pattern(img,id,out));
    assert(!memcmp(map,out,sizeof out));
    float a[]={0,45,90,heif_polarization_angle_no_filter()},d[4]={0};
    OK(heif_image_add_polarization_pattern(img,1,&id,2,2,a));
    assert(heif_image_get_polarization_pattern_index_for_component(img,id)==0);
    assert(heif_image_get_number_of_polarization_patterns(img)==1);
    uint32_t n=0,k=0;
    OK(heif_image_get_polarization_pattern_info(img,0,&n,&w,&h));
    assert(n==1&&w==2&&h==2);
    OK(heif_image_get_polarization_pattern_data(img,0,&k,d));
    assert(k==id&&!memcmp(a,d,sizeof a)&&heif_polarization_angle_is_no_filter(d[3]));
    heif_bad_pixel p={3,2},q={0};
    OK(heif_image_add_sensor_bad_pixels_map(img,1,&id,1,1,&r,1,&g,1,&p));
    assert(heif_image_get_number_of_sensor_bad_pixels_maps(img)==1);
    uint32_t rows,cols,pixels;
    int applied;
    OK(heif_image_get_sensor_bad_pixels_map_info(img,0,&n,&applied,&rows,&cols,&pixels));
    assert(n==1&&applied&&rows==1&&cols==1&&pixels==1);
    OK(heif_image_get_sensor_bad_pixels_map_data(img,0,&k,&rows,&cols,&q));
    assert(rows==r&&cols==g&&!memcmp(&p,&q,sizeof p));
    float gains[]={1,2,3,4},offsets[]={0,1,0,-1};
    OK(heif_image_add_sensor_nuc(img,1,&id,0,2,2,gains,offsets));
    assert(heif_image_get_number_of_sensor_nucs(img)==1);
    OK(heif_image_get_sensor_nuc_info(img,0,&n,&applied,&rows,&cols));
    assert(n==1&&!applied&&rows==2&&cols==2);
    OK(heif_image_get_sensor_nuc_data(img,0,&k,a,d));
    assert(k==id&&!memcmp(a,gains,sizeof a)&&!memcmp(d,offsets,sizeof d));
    printf("sensor %u %u %u %u %.2f\n",id,r,g,b,out[1].component_gain);
    heif_image_release(img);
}
static void write_file(heif_context *c,const char *path,int compression){
    heif_image *img=NULL;
    OK(heif_image_create(16,16,heif_colorspace_RGB,heif_chroma_444,&img));
    for(int k=3;k<=5;k++)OK(heif_image_add_plane(img,k,16,16,8));
    heif_encoder *e=NULL;
    OK(heif_context_get_encoder_for_format(c,heif_compression_uncompressed,&e));
    heif_unci_image_parameters *a=heif_unci_image_parameters_alloc(),*b=heif_unci_image_parameters_alloc();
    assert(a->version==1);
    a->image_width=32;a->image_height=32;a->tile_width=16;a->tile_height=16;a->compression=compression;
    heif_unci_image_parameters_copy(b,a);
    assert(b->tile_height==16&&b->image_width==32);
    heif_image_handle *h=NULL;
    OK(heif_context_add_empty_unci_image(c,b,NULL,img,&h));
    heif_unci_image_parameters_release(a);
    heif_unci_image_parameters_release(b);
    for(int j=3;j>=0;j--){
        for(int k=3;k<=5;k++){
            int stride;
            uint8_t *p=heif_image_get_plane(img,k,&stride);
            for(int row=0;row<16;row++)memset(p+stride*row,k+10*j,16);
        }
        OK(heif_context_add_image_tile(c,h,j%2,j/2,img,e));
    }
    heif_image_handle_set_gimi_component_content_id(h,0,"R");
    heif_image_handle_set_gimi_component_content_id(h,1,"G");
    heif_image_handle_set_gimi_component_content_id(h,2,"B");
    OK(heif_context_write_to_file(c,path));
    heif_image_handle_release(h);heif_encoder_release(e);heif_image_release(img);
}
static void read_file(heif_context *c,const char *path){
    OK(heif_context_read_from_file(c,path,NULL));
    heif_image_handle *h=NULL;OK(heif_context_get_primary_image_handle(c,&h));
    uint32_t ids[3];
    assert(heif_image_handle_get_number_of_components(h)==3);
    heif_image_handle_get_used_component_ids(h,ids);
    printf("cmpd %u ids %d\n",heif_image_handle_get_number_of_cmpd_components(h),heif_image_handle_has_gimi_component_content_ids(h));
    for(int j=0;j<3;j++){
        const char *s=heif_image_handle_get_gimi_component_content_id(h,j),*u=heif_image_handle_get_cmpd_component_type_uri(h,j);
        printf("%u %u %d %d %u %s %s\n",ids[j],heif_image_handle_get_component_type(h,ids[j]),
            heif_image_handle_get_component_bits_per_pixel(h,ids[j]),heif_image_handle_get_component_datatype(h,ids[j]),
            heif_image_handle_get_cmpd_component_type(h,j),s?s:"-",u?u:"-");
        if(s)heif_string_release(s);
        if(u)heif_string_release(u);
    }
    heif_image_tiling t={0};OK(heif_image_handle_get_image_tiling(h,0,&t));
    assert(t.num_columns==2&&t.num_rows==2);
    heif_image *img=NULL;OK(heif_decode_image(h,&img,1,3,NULL));
    for(int k=3;k<=5;k++){
        int stride;const uint8_t *p=heif_image_get_plane_readonly(img,k,&stride);
        assert(p&&stride>=32);
        for(int y=0;y<32;y++)for(int x=0;x<32;x++)assert(p[y*stride+x]==k+10*(x/16+2*(y/16)));
    }
    heif_image_release(img);
    OK(heif_image_handle_decode_image_tile(h,&img,1,3,NULL,1,0));
    int stride=0;const uint8_t *tile=heif_image_get_plane_readonly(img,3,&stride);
    assert(heif_image_get_width(img,3)==16&&tile&&stride>=16&&tile[0]==13);
    heif_image_release(img);heif_image_handle_release(h);puts("pixels 3072");
}
int main(int argc,char **argv){
    assert(argc>=3);init(argv[1]);
    heif_context *c=heif_context_alloc();
    if(!strcmp(argv[2],"test")){accessors();sensors();}
    else if(!strcmp(argv[2],"write"))write_file(c,argv[3],atoi(argv[4]));
    else read_file(c,argv[3]);
    heif_context_free(c);heif_deinit();
}
