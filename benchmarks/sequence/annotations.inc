// SPDX-License-Identifier: LGPL-3.0-or-later
#include <libheif/heif_text.h>
#include <libheif/heif_omaf.h>
#include <libheif/heif_tai_timestamps.h>

static std::string annotation_string(const char* s) {
    if (!s) return {};
    std::string result(s);
    heif_string_release(s);
    return result;
}

static void annotation_clock(const heif_tai_clock_info* c) {
    if (!c) throw std::runtime_error("missing taic");
    std::cout << c->time_uncertainty << ' ' << c->clock_resolution << ' '
              << c->clock_drift_rate << ' ' << int(c->clock_type);
}

static void annotation_stamp(const heif_tai_timestamp_packet* t) {
    if (!t) {std::cout << '-'; return;}
    std::cout << t->tai_timestamp << ' ' << (4*t->synchronization_state +
        2*t->timestamp_generation_failure + t->timestamp_is_modified);
}

static void write_annotations(heif_context* ctx, bool av1, const char* path, int mode, const std::string& route) {
    heif_tai_clock_info clock{1,4294967297ULL,999,-17,2};
    auto stamp=[](int n) {
        return heif_tai_timestamp_packet{1,10000000000000000000ULL+n,
            uint8_t(n&1),uint8_t((n>>1)&1),uint8_t((n>>2)&1)};
    };
    auto encoder=get_encoder(ctx,av1,-1);
    auto frame=[](){
        heif_image* img=nullptr;
        check(heif_image_create(size,size,heif_colorspace_YCbCr,heif_chroma_420,&img));
        auto result=own(img,heif_image_release);
        planes(img,8,false,true,size,size);
        return result;
    };
    if (mode<3 || mode>6) {
        auto image=frame();
        auto ts=stamp(5);
        if (route=="handle") check(heif_image_set_tai_timestamp(image.get(),&ts));
        else heif_image_set_omaf_image_projection(image.get(),heif_omaf_image_projection(mode));
        heif_image_handle* h=nullptr;
        check(heif_context_encode_image(ctx,image.get(),encoder.get(),nullptr,&h));
        auto handle=own(h,heif_image_handle_release);
        auto id=heif_image_handle_get_item_id(h);
        if (route=="handle") heif_image_handle_set_omaf_image_projection(h,heif_omaf_image_projection(mode));
        check(heif_item_set_property_tai_clock_info(ctx,id,&clock,nullptr));
        if (route!="handle") check(heif_item_set_property_tai_timestamp(ctx,id,&ts,nullptr));
        heif_image_handle_set_gimi_content_id(h,"image-17");
        if (route=="components") {
            heif_image_handle_set_gimi_component_content_id(h,0,"Y");
            heif_image_handle_set_gimi_component_content_id(h,2,"Cr");
        }
        for (int i=0;i<2;i++) {
            heif_text_item* item=nullptr;
            check(heif_image_handle_add_text_item(h,"text/plain",i?"Panorama":"全景图",&item));
            auto text=own(item,heif_text_item_release);
            check(heif_text_item_set_extended_language(item,i?"en":"zh-Hans",nullptr));
        }
    } else {
        bool sparse=mode%2==0;
        auto policy=sparse?heif_sample_aux_info_presence_optional:heif_sample_aux_info_presence_mandatory;
        heif_context_set_sequence_timescale(ctx,scale);
        auto opt=own(heif_track_options_alloc(),heif_track_options_release);
        heif_track_options_set_timescale(opt.get(),scale);
        heif_track_options_set_interleaved_sample_aux_infos(opt.get(),mode>=5);
        check(heif_track_options_enable_sample_tai_timestamps(opt.get(),&clock,policy));
        heif_track_options_enable_sample_gimi_content_ids(opt.get(),policy);
        heif_track_options_set_gimi_track_id(opt.get(),"visual");
        auto enc=own(heif_sequence_encoding_options_alloc(),heif_sequence_encoding_options_release);
        enc->gop_structure=heif_sequence_gop_structure_lowdelay;
        enc->keyframe_distance_max=3;
        enc->save_alpha_channel=0;
        heif_track* t=nullptr;
        check(heif_context_add_visual_sequence_track(ctx,size,size,heif_track_type_image_sequence,opt.get(),enc.get(),&t));
        auto visual=own(t,heif_track_release);
        for (int i=0;i<4;i++){
            auto img=frame();
            heif_image_set_duration(img.get(),20+i);
            auto ts=stamp(i);
            if (!sparse || !(i%2)) check(heif_image_set_tai_timestamp(img.get(),&ts));
            if (!sparse || i==1 || i==2)
                heif_image_set_gimi_sample_content_id(img.get(),("visual-"+std::string(i+1,'x')).c_str());
            check(heif_track_encode_sequence_image(t,img.get(),encoder.get(),enc.get()));
        }
        check(heif_track_encode_end_of_sequence(t,encoder.get()));
        heif_track_options_set_gimi_track_id(opt.get(),"events");
        check(heif_context_add_uri_metadata_sequence_track(ctx,"urn:example:events",opt.get(),&t));
        auto events=own(t,heif_track_release);
        heif_track_add_reference_to_track(t,heif_track_reference_type_description,visual.get());
        for (int i=0;i<4;i++){
            auto sample=own(heif_raw_sequence_sample_alloc(),heif_raw_sequence_sample_release);
            heif_raw_sequence_sample_set_duration(sample.get(),20+i);
            uint8_t bytes[]={uint8_t(i),255,0};
            check(heif_raw_sequence_sample_set_data(sample.get(),bytes,sizeof(bytes)));
            auto ts=stamp(i+4);
            if (!sparse || !(i%2)) heif_raw_sequence_sample_set_tai_timestamp(sample.get(),&ts);
            if (!sparse || i==1 || i==2)
                heif_raw_sequence_sample_set_gimi_sample_content_id(sample.get(),("events-"+std::string(i+1,'x')).c_str());
            check(heif_track_add_raw_sequence_sample(t,sample.get()));
        }
    }
    check(heif_context_write_to_file(ctx,path));
}

static void read_annotations(heif_context* ctx, const char* path) {
    check(heif_context_read_from_file(ctx,path,nullptr));
    if (!heif_context_has_sequence(ctx)) {
        heif_image_handle* h=nullptr;
        check(heif_context_get_primary_image_handle(ctx,&h));
        auto handle=own(h,heif_image_handle_release);
        auto id=heif_image_handle_get_item_id(h);
        heif_tai_clock_info* c=nullptr;
        check(heif_item_get_property_tai_clock_info(ctx,id,&c));
        auto clock=own(c,heif_tai_clock_info_release);
        annotation_clock(c);
        std::cout << ' ';
        heif_tai_timestamp_packet* ts=nullptr;
        check(heif_item_get_property_tai_timestamp(ctx,id,&ts));
        auto stamp=own(ts,heif_tai_timestamp_packet_release);
        annotation_stamp(ts);
        auto projection=heif_image_handle_get_omaf_image_projection(h);
        std::cout << ' ' << annotation_string(heif_image_handle_get_gimi_content_id(h))
                  << ' ' << int(projection) << '\n';
        for (int i=0;i<heif_image_handle_has_gimi_component_content_ids(h);i++)
            std::cout << "component " << annotation_string(heif_image_handle_get_gimi_component_content_id(h,i)) << '\n';
        heif_item_id ids[2]{};
        if (heif_image_handle_get_number_of_text_items(h)!=2 || heif_image_handle_get_list_of_text_item_ids(h,ids,2)!=2)
            throw std::runtime_error("text item count");
        for (auto text_id:ids){
            heif_text_item* item=nullptr;
            check(heif_context_get_text_item(ctx,text_id,&item));
            auto text=own(item,heif_text_item_release);
            if (heif_text_item_get_id(item)!=text_id) throw std::runtime_error("text id");
            char* lang=nullptr;
            check(heif_text_item_get_property_extended_language(item,&lang));
            std::cout << annotation_string(lang) << ' ' << annotation_string(heif_text_item_get_content(item)) << '\n';
        }
        heif_image* im=nullptr;
        check(heif_decode_image(h,&im,heif_colorspace_undefined,heif_chroma_undefined,nullptr));
        auto photo=own(im,heif_image_release);
        if (heif_image_get_omaf_image_projection(im)!=projection) throw std::runtime_error("decoded projection");
        heif_tai_timestamp_packet* decoded=nullptr;
        check(heif_image_get_tai_timestamp(im,&decoded));
        auto packet=own(decoded,heif_tai_timestamp_packet_release);
        if (decoded->tai_timestamp!=ts->tai_timestamp) throw std::runtime_error("decoded itai");
        planes(im,8,false,false,size,size);
        return;
    }
    auto other=own(heif_context_alloc(),heif_context_free);
    check(heif_context_read_from_file(other.get(),path,nullptr));
    auto visual=own(heif_context_get_track(other.get(),0),heif_track_release);
    std::vector<uint32_t> ids(heif_context_number_of_sequence_tracks(ctx));
    heif_context_get_track_ids(ctx,ids.data());
    for (auto id:ids) {
        auto t=own(heif_context_get_track(ctx,id),heif_track_release);
        std::cout << annotation_string(heif_track_get_gimi_track_content_id(t.get())) << ' ';
        annotation_clock(heif_track_get_tai_clock_info_of_first_cluster(t.get()));
        std::cout << '\n';
        if (heif_track_get_number_of_sample_aux_infos(t.get())!=2) throw std::runtime_error("sample info count");
        heif_sample_aux_info_type types[2]{};
        heif_track_get_sample_aux_info_types(t.get(),types);
        if (types[0].type!=heif_fourcc('s','t','a','i') || types[1].type!=heif_fourcc('s','u','i','d')
            || types[0].parameter || types[1].parameter) throw std::runtime_error("sample info types");
        for(int i=0;i<4;i++){
            heif_raw_sequence_sample* s=nullptr;
            check(heif_track_get_next_raw_sequence_sample(t.get(),&s));
            auto sample=own(s,heif_raw_sequence_sample_release);
            auto ts=heif_raw_sequence_sample_get_tai_timestamp(s);
            if (!!ts!=!!heif_raw_sequence_sample_has_tai_timestamp(s)) throw std::runtime_error("sample presence");
            annotation_stamp(ts);
            auto content=annotation_string(heif_raw_sequence_sample_get_gimi_sample_content_id(s));
            std::cout << ' ' << content << '\n';
            if (id==heif_track_get_id(visual.get())) {
                heif_image* img=nullptr;
                check(heif_track_decode_next_image(visual.get(),&img,heif_colorspace_undefined,heif_chroma_undefined,nullptr));
                auto frame=own(img,heif_image_release);
                heif_tai_timestamp_packet* decoded=nullptr;
                check(heif_image_get_tai_timestamp(img,&decoded));
                std::unique_ptr<heif_tai_timestamp_packet,decltype(&heif_tai_timestamp_packet_release)>
                    packet(decoded,heif_tai_timestamp_packet_release);
                if (!!decoded!=!!ts || (ts && (decoded->tai_timestamp!=ts->tai_timestamp ||
                    decoded->synchronization_state!=ts->synchronization_state ||
                    decoded->timestamp_generation_failure!=ts->timestamp_generation_failure ||
                    decoded->timestamp_is_modified!=ts->timestamp_is_modified)) ||
                    content!=annotation_string(heif_image_get_gimi_sample_content_id(img)))
                    throw std::runtime_error("decoded visual sample annotations");
            }
        }
    }
}
