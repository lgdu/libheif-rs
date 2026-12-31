// SPDX-License-Identifier: LGPL-3.0-or-later
#include "author.h"
#ifndef HEIF_NATIVE_TRACE
#include <openssl/evp.h>
#endif
#include <libheif/heif_sequences.h>
#include <libheif/heif_omaf.h>

static void create(heif_context *c,const char *path,int codec) {
    heif_encoder *enc=NULL;
    OK(heif_context_get_encoder_for_format(c,(enum heif_compression_format)codec,&enc));
    heif_context_set_sequence_timescale(c,1000);
    heif_context_set_number_of_sequence_repetitions(c,2);
    heif_track_options *t=heif_track_options_alloc();
    heif_track_options_set_timescale(t,1000);
    heif_track_options_set_interleaved_sample_aux_infos(t,0);
    heif_track_options_set_gimi_track_id(t,"colour");
    heif_tai_clock_info *clock=heif_tai_clock_info_alloc();
    clock->clock_resolution=3;
    OK(heif_track_options_enable_sample_tai_timestamps(t,clock,heif_sample_aux_info_presence_optional));
    heif_track_options_enable_sample_gimi_content_ids(t,heif_sample_aux_info_presence_optional);
    heif_sequence_encoding_options *o=heif_sequence_encoding_options_alloc(),*b=heif_sequence_encoding_options_alloc();
    if(getenv("HEIF_TEST_INTRA"))o->gop_structure=heif_sequence_gop_structure_intra_only;
    heif_sequence_encoding_options_copy(b,o);
    heif_track *v=NULL,*m=NULL;
    OK(heif_context_add_visual_sequence_track(c,64,64,heif_track_type_image_sequence,t,b,&v));
    heif_track_options_set_gimi_track_id(t,"metadata");
    OK(heif_context_add_uri_metadata_sequence_track(c,uri,t,&m));
    heif_track_add_reference_to_track(m,TAG("cdsc"),v);
    for(int i=0;i<3;i++) {
        heif_image *img=NULL;
        OK(heif_image_create(64,64,heif_colorspace_RGB,heif_chroma_interleaved_RGB,&img));
        OK(heif_image_add_plane(img,heif_channel_interleaved,64,64,8));
        int stride;
        uint8_t *p=heif_image_get_plane(img,heif_channel_interleaved,&stride);
        fill(p,stride,64,64,3);
        for(int y=0;y<64;y++) for(int x=0;x<64;x++) p[y*stride+3*x]=i*95;
        heif_tai_timestamp_packet *ts=heif_tai_timestamp_packet_alloc();
        ts->tai_timestamp=123456+i;
        OK(heif_image_set_tai_timestamp(img,ts));
        heif_image_set_gimi_sample_content_id(img,"visual");
        heif_image_set_duration(img,40+i);
        heif_image_set_omaf_image_projection(img,heif_omaf_image_projection_flat);
        assert(heif_image_get_omaf_image_projection(img)==heif_omaf_image_projection_flat);
        OK(heif_track_encode_sequence_image(v,img,enc,b));
        heif_image_release(img);
        heif_raw_sequence_sample *s=heif_raw_sequence_sample_alloc();
        OK(heif_raw_sequence_sample_set_data(s,blob,sizeof(blob)));
        heif_raw_sequence_sample_set_duration(s,40+i);
        heif_raw_sequence_sample_set_tai_timestamp(s,ts);
        heif_raw_sequence_sample_set_gimi_sample_content_id(s,"sample");
        OK(heif_track_add_raw_sequence_sample(m,s));
        heif_raw_sequence_sample_release(s);
        heif_tai_timestamp_packet_release(ts);
    }
    OK(heif_track_encode_end_of_sequence(v,enc));
    OK(heif_context_write_to_file(c,path));
    heif_tai_clock_info_release(clock);
    heif_encoder_release(enc);
    heif_track_release(v);
    heif_track_release(m);
    heif_track_options_release(t);
    heif_sequence_encoding_options_release(o);
    heif_sequence_encoding_options_release(b);
}
static void label(const char *s) {
    printf(" %s",s?s:"-");
    if(s) heif_string_release(s);
}
static void inspect(heif_context *c,const char *path,int limit) {
#ifdef HEIF_NATIVE_TRACE
    // Hash all visible bytes together in the portable test driver.
    FILE *pixels=fopen("planes.bin","wb");
    assert(pixels);
#endif
    if (getenv("HEIF_TEST_CAP")) heif_context_get_security_limits(c)->max_sequence_frames=4;
    OK(heif_context_read_from_file(c,path,NULL));
    int n=heif_context_number_of_sequence_tracks(c);
    assert(heif_context_has_sequence(c)&&n>0&&n<=32);
    uint32_t ids[32]={0};
    heif_context_get_track_ids(c,ids);
    heif_track *def=heif_context_get_track(c,0);
    printf("movie %d %u %llu %u\n",n,heif_context_get_sequence_timescale(c),
           (unsigned long long)heif_context_get_sequence_duration(c),heif_track_get_id(def));
    heif_track_release(def);
    for(int i=0;i<n;i++){
        heif_track *t=heif_context_get_track(c,ids[i]);
        assert(t&&heif_track_get_id(t)==ids[i]);
        uint32_t type=heif_track_get_track_handler_type(t);
        printf("track %u %08x %08x %u %d %d",ids[i],type,heif_track_get_sample_entry_type_of_first_cluster(t),
               heif_track_get_timescale(t),heif_track_has_alpha_channel(t),heif_track_get_auxiliary_info_type(t));
        label(heif_track_get_auxiliary_info_type_urn(t));
        label(heif_track_get_gimi_track_content_id(t));
        const heif_tai_clock_info *ci=heif_track_get_tai_clock_info_of_first_cluster(t);
        printf(" clock=%u",ci?ci->clock_resolution:0);
        int a=heif_track_get_number_of_sample_aux_infos(t);
        heif_sample_aux_info_type aux[32];
        assert(a>=0&&a<=32);
        if(a) heif_track_get_sample_aux_info_types(t,aux);
        printf(" aux=%d",a);
        uint32_t kinds[32],targets[32];
        size_t k=heif_track_get_number_of_track_reference_types(t);
        assert(k<=32);
        if(k) heif_track_get_track_reference_types(t,kinds);
        for(size_t j=0;j<k;j++){
            size_t num=heif_track_get_number_of_track_reference_of_type(t,kinds[j]);
            assert(num&&num<=32&&heif_track_get_references_from_track(t,kinds[j],targets)==num);
            printf(" ref=%08x.%u",kinds[j],targets[0]);
        }
        printf(" reverse=%zu\n",heif_track_find_referring_tracks(t,TAG("cdsc"),targets,32));
        if(type==heif_track_type_metadata){
            const char *s=NULL;
            OK(heif_track_get_urim_sample_entry_uri_of_first_cluster(t,&s));
            label(s);
            for(int j=0;j<10;j++){
                heif_raw_sequence_sample *r=NULL;
                heif_error rc=heif_track_get_next_raw_sequence_sample(t,&r);
                if(rc.code){printf(" end=%d\n",rc.code);break;}
                size_t len;
                const uint8_t *p=heif_raw_sequence_sample_get_data(r,&len);
                assert(len==heif_raw_sequence_sample_get_data_size(r)&&len==sizeof(blob)&&!memcmp(p,blob,len));
                printf(" data=%zu.%u",len,heif_raw_sequence_sample_get_duration(r));
                if(heif_raw_sequence_sample_has_tai_timestamp(r)) printf(".%llu",(unsigned long long)heif_raw_sequence_sample_get_tai_timestamp(r)->tai_timestamp);
                label(heif_raw_sequence_sample_get_gimi_sample_content_id(r));
                heif_raw_sequence_sample_release(r);
            }
        }else if(type==heif_track_type_image_sequence||type==heif_track_type_video){
            uint16_t w,h;
            OK(heif_track_get_image_resolution(t,&w,&h));
            printf("%ux%u plays=%u\n",w,h,heif_track_get_number_of_repetitions(t));
            heif_decoding_options *opts=heif_decoding_options_alloc();
            if (getenv("HEIF_TEST_ONCE")) opts->ignore_sequence_editlist=1;
            for(int j=0;j<=limit;j++){
                heif_image *img=NULL;
                heif_error rc=heif_track_decode_next_image(t,&img,heif_colorspace_undefined,heif_chroma_undefined,opts);
                if(rc.code){printf("end=%d\n",rc.code);assert(rc.code==13);break;}
                int stride;
                const uint8_t *p=heif_image_get_plane_readonly(img,heif_channel_Y,&stride);
#ifndef HEIF_NATIVE_TRACE
                EVP_MD_CTX *ctx=EVP_MD_CTX_new();
                assert(ctx&&EVP_DigestInit_ex(ctx,EVP_sha256(),NULL));
#endif
                assert(p&&heif_image_get_width(img,heif_channel_Y)==w&&heif_image_get_height(img,heif_channel_Y)==h);
                for(int plane=0;plane<=2;plane++){
                    if(!heif_image_has_channel(img,plane))continue;
                    p=heif_image_get_plane_readonly(img,plane,&stride);
                    int width=heif_image_get_width(img,plane)*(heif_image_get_bits_per_pixel_range(img,plane)>8?2:1);
                    int height=heif_image_get_height(img,plane);
                    assert(p&&width>0&&stride>=width);
#ifdef HEIF_NATIVE_TRACE
                    for(int y=0;y<height;y++) assert(fwrite(p+y*stride,1,width,pixels)==(size_t)width);
#else
                    for(int y=0;y<height;y++) assert(EVP_DigestUpdate(ctx,p+y*stride,width));
#endif
                }
                heif_tai_timestamp_packet *ts=NULL;
                OK(heif_image_get_tai_timestamp(img,&ts));
                printf("frame %d %u ",j,heif_image_get_duration(img));
#ifndef HEIF_NATIVE_TRACE
                unsigned char hash[32];
                assert(EVP_DigestFinal_ex(ctx,hash,NULL));
                EVP_MD_CTX_free(ctx);
                for(size_t k=0;k<sizeof(hash);k++)printf("%02x",hash[k]);
#endif
                printf(" %llu",(unsigned long long)(ts?ts->tai_timestamp:0));
                label(heif_image_get_gimi_sample_content_id(img));
                puts("");
                if(ts) heif_tai_timestamp_packet_release(ts);
                heif_image_release(img);
            }
            heif_decoding_options_free(opts);
        }
        heif_track_release(t);
    }
#ifdef HEIF_NATIVE_TRACE
    assert(!fclose(pixels));
#endif
}
int main(int argc,char **argv) {
    assert(argc==5);
    init(argv[1]);
#ifndef HEIF_NATIVE_TRACE
    if(!strcmp(argv[2],"de265-version")){
        const char *(*version)(void)=dlsym(RTLD_DEFAULT,"de265_get_version");
        assert(version);
        puts(version());
        heif_deinit();
        return 0;
    }
#endif
    heif_context *c=heif_context_alloc();
    if(!strcmp(argv[2],"write")) create(c,argv[3],atoi(argv[4]));
    else inspect(c,argv[3],atoi(argv[4]));
    heif_context_free(c);
    heif_deinit();
}
