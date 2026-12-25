// SPDX-License-Identifier: LGPL-3.0-or-later
#include <libheif/heif_items.h>
#include <libheif/heif_properties.h>

static void depth_plane(heif_image* im, int bits, bool writing) {
    if (writing) check(heif_image_add_plane(im, heif_channel_Y, 64, 64, bits));
    size_t stride=0, len=bits==8 ? 64 : 128;
    auto* p=heif_image_get_plane2(im,heif_channel_Y,&stride);
    if (!p || stride<len || heif_image_get_width(im,heif_channel_Y)!=64 ||
        heif_image_get_height(im,heif_channel_Y)!=64 ||
        heif_image_get_bits_per_pixel_range(im,heif_channel_Y)!=bits)
        throw std::runtime_error("depth layout");
    for (int i=0;i<64;++i) {
        auto* row=reinterpret_cast<char*>(p+i*stride);
        if (writing) std::cin.read(row,len);
        else std::cout.write(row,len);
    }
}

static void album_write(heif_context* ctx,bool av1,const char* path,int bits,int primary) {
    for (int i=1;i<=5;++i) {
        bool mono=i>=4;
        int w=i==2 ? 128 : 64;
        auto enc=get_encoder(ctx,av1,-1);
        heif_image* p=nullptr;
        check(heif_image_create(w,64,mono ? heif_colorspace_monochrome : heif_colorspace_YCbCr,
                                  mono ? heif_chroma_monochrome : heif_chroma_420,&p));
        auto frame=own(p,heif_image_release);
        if (mono) depth_plane(p,bits,true);
        else planes(p,bits,false,true,w,64);
        heif_image_handle* raw=nullptr;
        check(heif_context_encode_image(ctx,p,enc.get(),nullptr,&raw));
        auto handle=own(raw,heif_image_handle_release);
        if (heif_image_handle_get_item_id(raw)!=static_cast<uint32_t>(i))
            throw std::runtime_error("unexpected item ID");
        if (i==primary) check(heif_context_set_primary_image(ctx,raw));
    }
    // libheif has no typed depth writer. Attach independently generated
    // SEI and intrinsics with the public property and reference APIs.
    for (int id : {4,5}) {
        for (auto type : {heif_fourcc('a','u','x','C'),heif_fourcc('c','m','i','n')}) {
            uint32_t len;
            std::cin.read(reinterpret_cast<char*>(&len),4);
            if (len>4096) throw std::runtime_error("fixture size");
            std::vector<uint8_t> data(len);
            std::cin.read(reinterpret_cast<char*>(data.data()),len);
            heif_property_id prop=0;
            check(heif_item_add_raw_property(ctx,id,type,nullptr,data.data(),len,
                                             type==heif_fourcc('a','u','x','C'),&prop));
        }
        check(heif_context_add_item_reference(ctx,heif_fourcc('a','u','x','l'),id,id==4 ? 1 : 3));
    }
    encode(ctx,av1,path,bits,false,3,1,-1,0,0,false,false);
}

static void album_read(heif_context* ctx,bool av1,char** args,int bits) {
    check(heif_context_read_from_file(ctx,args[3],nullptr));
    uint32_t primary=0,ids[3]{};
    check(heif_context_get_primary_image_ID(ctx,&primary));
    if (primary!=std::stoul(args[5]) || heif_context_get_number_of_top_level_images(ctx)!=3 ||
        heif_context_get_list_of_top_level_image_IDs(ctx,ids,3)!=3)
        throw std::runtime_error("album primary or count");
    std::sort(ids,ids+3);
    auto opts=own(heif_decoding_options_alloc(),heif_decoding_options_free);
    opts->decoder_id=av1 ? "dav1d" : "libde265";
    opts->num_codec_threads=std::stoi(args[8]);
    opts->output_image_nclx_profile_passthrough=1;
    opts->strict_decoding=1;
    for (uint32_t i=1;i<=5;++i) {
        bool mono=i>=4;
        uint32_t master=mono ? (i==4 ? 1 : 3) : i;
        if (ids[master-1]!=master) throw std::runtime_error("top-level IDs");
        heif_image_handle* h=nullptr;
        check(heif_context_get_image_handle(ctx,master,&h));
        auto parent=own(h,heif_image_handle_release);
        if (heif_image_handle_get_number_of_depth_images(h)!=(master==2 ? 0 : 1) ||
            heif_image_handle_has_camera_intrinsic_matrix(h)) throw std::runtime_error("parent calibration");
        decltype(parent) child(nullptr,heif_image_handle_release);
        if (mono) {
            uint32_t id=0;
            if (heif_image_handle_get_list_of_depth_image_IDs(h,&id,1)!=1 || id!=i)
                throw std::runtime_error("depth ID");
            const heif_depth_representation_info* info=nullptr;
            if (!heif_image_handle_get_depth_image_representation_info(h,id,&info))
                throw std::runtime_error("missing depth representation");
            auto rep=own(info,heif_depth_representation_info_free);
            int kind=(std::stoi(args[6])+int(i)-4)%4;
            bool d=kind%2;
            if (info->version!=1 || info->depth_representation_type!=kind ||
                info->has_z_near!=!d || info->has_z_far!=!d || info->has_d_min!=d || info->has_d_max!=d ||
                (d && (info->d_min!=-2 || info->d_max!=30 || info->disparity_reference_view!=7)) ||
                (!d && (info->z_near!=0.5 || info->z_far!=16)) || info->depth_nonlinear_representation_model_size!=0)
                throw std::runtime_error("representation fields");
            check(heif_image_handle_get_depth_image_handle(parent.get(),id,&h));
            child.reset(h);
            heif_camera_intrinsic_matrix m{};
            check(heif_image_handle_get_camera_intrinsic_matrix(h,&m));
            if (m.focal_length_x!=48 || m.focal_length_y!=(kind>=2 ? 80 : 48) ||
                m.principal_point_x!=32 || m.principal_point_y!=24 || m.skew!=(kind>=2 ? -0.125 : 0.))
                throw std::runtime_error("camera fields");
        }
        heif_image* raw=nullptr;
        check(heif_decode_image(h,&raw,heif_colorspace_undefined,heif_chroma_undefined,opts.get()));
        auto im=own(raw,heif_image_release);
        if (mono) depth_plane(raw,bits,false);
        else planes(raw,bits,false,false,i==2 ? 128 : 64,64);
    }
    const bool depth=std::stoi(args[7]);
    if (!heif_context_has_sequence(ctx) || heif_context_number_of_sequence_tracks(ctx)!=(depth ? 3 : 1))
        throw std::runtime_error("movie track count");
    auto main=own(heif_context_get_track(ctx,0),heif_track_release);
    decltype(main) z(nullptr,heif_track_release);
    if (depth) {
        z.reset(heif_context_get_track(ctx,2));
        if (!z) throw std::runtime_error("depth track");
        require_link(z.get(),heif_fourcc('a','u','x','l'),heif_track_get_id(main.get()));
    }
    for (int i=0;i<=6;++i) {
        uint32_t dt=0;
        for (auto* t : {main.get(),z.get()}) {
            if (!t) continue;
            heif_image* raw=nullptr;
            auto e=heif_track_decode_next_image(t,&raw,heif_colorspace_undefined,heif_chroma_undefined,opts.get());
            if (i==6 && e.code==heif_error_End_of_sequence) continue;
            check(e);
            auto im=own(raw,heif_image_release);
            if (i==6 || heif_track_get_timescale(t)!=1000) throw std::runtime_error("movie timing");
            if (t==main.get()) {
                dt=heif_image_get_duration(raw);
                std::cout.write(reinterpret_cast<char*>(&dt),4);
                planes(raw,bits,false,false,64,64);
            } else {
                if (heif_image_get_duration(raw)!=dt) throw std::runtime_error("depth clock");
                depth_plane(raw,bits,false);
            }
        }
    }
    if (depth) {
        auto meta=own(heif_context_get_track(ctx,3),heif_track_release);
        require_link(meta.get(),heif_fourcc('c','d','s','c'),2);
        const char* uri=nullptr;
        check(heif_track_get_urim_sample_entry_uri_of_first_cluster(meta.get(),&uri));
        std::string label(uri);
        heif_string_release(uri);
        bool timed=std::stoi(args[7])==2;
        if (label!=std::string("https://github.com/lgdu/libheif-rs/blob/main/docs/sequence-depth.zh-CN.md#calibration-v")+(timed?"2":"1"))
            throw std::runtime_error("calibration URI");
        const uint32_t dt[]={3600,1800,2700};
        for (int i=0;i<(timed?6:1);++i) {
            heif_raw_sequence_sample* raw=nullptr;
            check(heif_track_get_next_raw_sequence_sample(meta.get(),&raw));
            auto sample=own(raw,heif_raw_sequence_sample_release);
            size_t n=0;
            auto* data=heif_raw_sequence_sample_get_data(raw,&n);
            if (heif_raw_sequence_sample_get_duration(raw)!=(timed?dt[i%3]:180u) ||
                heif_track_get_timescale(meta.get())!=(timed?90000:1000))
                throw std::runtime_error("metadata duration");
            std::cout.write(reinterpret_cast<const char*>(data),n);
        }
    }
}

static void public_depth(heif_context* ctx,bool animation,const char* path) {
    check(heif_context_read_from_file(ctx,path,nullptr));
    auto emit=[](heif_image* p) {
        auto im=own(p,heif_image_release);
        int w=heif_image_get_width(p,heif_channel_Y),h=heif_image_get_height(p,heif_channel_Y);
        int bits=heif_image_get_bits_per_pixel_range(p,heif_channel_Y);
        std::cout << w << ' ' << h << ' ' << bits << '\n';
        size_t stride=0, len=w*(bits==8 ? 1 : 2);
        auto* data=heif_image_get_plane_readonly2(p,heif_channel_Y,&stride);
        if (!data || stride<len) throw std::runtime_error("depth samples");
        for (int y=0;y<h;++y) std::cout.write(reinterpret_cast<const char*>(data+y*stride),len);
    };
    auto opts=own(heif_decoding_options_alloc(),heif_decoding_options_free);
    opts->decoder_id=animation ? "dav1d" : "libde265";
    opts->output_image_nclx_profile_passthrough=1;
    if (animation) {
        std::vector<uint32_t> ids(heif_context_number_of_sequence_tracks(ctx));
        heif_context_get_track_ids(ctx,ids.data());
        for (auto id:ids) {
            auto track=own(heif_context_get_track(ctx,id),heif_track_release);
            if (heif_track_get_track_handler_type(track.get())!=heif_track_type_auxiliary) continue;
            std::unique_ptr<const char[]> urn(heif_track_get_auxiliary_info_type_urn(track.get()));
            if (!urn || std::string(urn.get())!="urn:mpeg:mpegB:cicp:systems:auxiliary:depth") continue;
            for (int i=0;i<5;++i) {
                heif_image* p=nullptr;
                check(heif_track_decode_next_image(track.get(),&p,heif_colorspace_undefined,
                                                   heif_chroma_undefined,opts.get()));
                emit(p);
            }
            return;
        }
        throw std::runtime_error("no public depth track");
    }
    heif_image_handle* h=nullptr;
    check(heif_context_get_primary_image_handle(ctx,&h));
    auto master=own(h,heif_image_handle_release);
    uint32_t id=0;
    const heif_depth_representation_info* info=nullptr;
    if (heif_image_handle_get_list_of_depth_image_IDs(h,&id,1)!=1 ||
        heif_image_handle_get_depth_image_representation_info(h,id,&info))
        throw std::runtime_error("expected uncalibrated depth");
    check(heif_image_handle_get_depth_image_handle(master.get(),id,&h));
    auto child=own(h,heif_image_handle_release);
    heif_image* p=nullptr;
    check(heif_decode_image(h,&p,heif_colorspace_undefined,heif_chroma_undefined,opts.get()));
    emit(p);
}
