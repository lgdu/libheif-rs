// SPDX-License-Identifier: LGPL-3.0-or-later
// Build against the pinned Catch2 fixture generator. The mock decoder is
// registered only by its own test cases in a separate executable.
#include "sequence_no_decoder_output.cc"
#include <fstream>
#include <memory>
#include <string>

namespace {
template<typename T, class D> auto owner(T* p, D d) {
  REQUIRE(p != nullptr);
  return std::unique_ptr<T,D>(p,d);
}
void check_ok(heif_error e) {
  INFO((e.message ? e.message : ""));
  REQUIRE(e.code == heif_error_Ok);
}
heif_error append_bytes(heif_context*,const void* p,size_t n,void* user) {
  static_cast<std::ostream*>(user)->write(static_cast<const char*>(p),n);
  return {heif_error_Ok,heif_suberror_Unspecified,nullptr};
}
auto source(int width,int height,int index,int duration) {
  heif_image* pix=nullptr;
  check_ok(heif_image_create(width,height,heif_colorspace_YCbCr,heif_chroma_420,&pix));
  auto img=owner(pix,heif_image_release);
  auto profile=owner(heif_nclx_color_profile_alloc(),heif_nclx_color_profile_free);
  profile->color_primaries=static_cast<heif_color_primaries>(6);
  profile->transfer_characteristics=static_cast<heif_transfer_characteristics>(6);
  profile->matrix_coefficients=static_cast<heif_matrix_coefficients>(6);
  profile->full_range_flag=1;
  check_ok(heif_image_set_nclx_color_profile(pix,profile.get()));
  int i=0;
  for(auto plane:{heif_channel_Y,heif_channel_Cb,heif_channel_Cr}) {
    const int w=i?(width+1)/2:width, h=i?(height+1)/2:height;
    check_ok(heif_image_add_plane(pix,plane,w,h,8));
    size_t stride=0;
    auto p=heif_image_get_plane2(pix,plane,&stride);
    REQUIRE(p != nullptr);
    for(int y=0;y<h;++y) for(int x=0;x<w;++x)
      p[y*stride+x]=i ? 70+(i*37+x*3+y*2+index*9)%110 : (3*x+5*y+index*51)%256;
    ++i;
  }
  heif_image_set_duration(pix,duration);
  return img;
}
void generate(const std::string& file,int w,int h,int quality,bool movie) {
  auto ctx=owner(heif_context_alloc(),heif_context_free);
  heif_encoder* raw=nullptr;
  check_ok(heif_context_get_encoder_for_format(ctx.get(),heif_compression_JPEG,&raw));
  auto encoder=owner(raw,heif_encoder_release);
  if (quality == 50) {
    int default_quality = -1;
    check_ok(heif_encoder_get_parameter_integer(raw, "quality", &default_quality));
    REQUIRE(default_quality == quality);
  } else {
    check_ok(heif_encoder_set_lossy_quality(raw,quality));
  }
  if(movie) {
    heif_context_set_number_of_sequence_repetitions(ctx.get(),2);
    heif_track* t=nullptr;
    check_ok(heif_context_add_visual_sequence_track(ctx.get(),w,h,heif_track_type_image_sequence,
                                                   nullptr,nullptr,&t));
    auto track=owner(t,heif_track_release);
    auto options=owner(heif_sequence_encoding_options_alloc(),heif_sequence_encoding_options_release);
    options->gop_structure=heif_sequence_gop_structure_intra_only;
    int index=0;
    for(int dt:{100,250,400}) {
      auto img=source(w,h,index++,dt);
      check_ok(heif_track_encode_sequence_image(t,img.get(),raw,options.get()));
    }
    check_ok(heif_track_encode_end_of_sequence(t,raw));
  } else {
    auto img=source(w,h,0,0);
    check_ok(heif_context_encode_image(ctx.get(),img.get(),raw,nullptr,nullptr));
  }
  std::ofstream out(file,std::ios::binary);
  heif_writer writer{};
  writer.writer_api_version=1;
  writer.write=append_bytes;
  check_ok(heif_context_write(ctx.get(),&writer,&out));
  REQUIRE(out.good());
}
void dump(heif_image* pic,std::ostream& out,bool movie) {
  auto word=[&](uint32_t v){for(int i=0;i<4;i++) out.put(static_cast<char>(v>>(8*i)));};
  word(heif_image_get_primary_width(pic));
  word(heif_image_get_primary_height(pic));
  const bool mono=heif_image_get_colorspace(pic)==heif_colorspace_monochrome;
  REQUIRE((mono || heif_image_get_colorspace(pic)==heif_colorspace_YCbCr));
  word(mono ? 0 : heif_image_get_chroma_format(pic));
  word(movie ? heif_image_get_duration(pic) : 0);
  for(auto plane:{heif_channel_Y,heif_channel_Cb,heif_channel_Cr}){
    if(mono && plane!=heif_channel_Y)break;
    REQUIRE(heif_image_get_bits_per_pixel_range(pic,plane)==8);
    const int w=heif_image_get_width(pic,plane), h=heif_image_get_height(pic,plane);
    size_t stride=0;
    const auto* data=heif_image_get_plane_readonly2(pic,plane,&stride);
    REQUIRE(data!=nullptr);
    REQUIRE((w>0 && h>0 && stride>=static_cast<size_t>(w)));
    for(int y=0;y<h;y++)out.write(reinterpret_cast<const char*>(data+y*stride),w);
  }
}
} // namespace

TEST_CASE("make jpeg inputs") {
  REQUIRE(std::string(heif_get_version())=="1.23.7");
  for(auto entry : {"jpeg","ffmpeg"}) {
    const heif_decoder_descriptor* desc[32]{};
    int n=heif_get_decoder_descriptors(heif_compression_JPEG,desc,32);
    bool found=false;
    for(int i=0;i<n;i++) {
      const auto* name=heif_decoder_descriptor_get_id_name(desc[i]);
      if(name && std::string(name)==entry)found=true;
    }
    REQUIRE(found);
  }
  for(int q:{0,50,90,100})
    generate("still-ref-"+std::to_string(q),65,47,q,false);
  generate("movie-ref",64,64,90,true);
  for(bool mixed:{false,true}) {
    auto file=mixed?build_endless_hevc_then_jpeg_sequence():build_endless_jpeg_sequence();
    std::ofstream out(mixed?"mock-switch":"mock-jpeg",std::ios::binary);
    out.write(reinterpret_cast<const char*>(file.data()),file.size());
    REQUIRE(out.good());
  }
}

TEST_CASE("read jpeg input") {
  std::string file,plugin;
  int threads,raw;
  std::ifstream req("request");
  REQUIRE(bool(req>>file>>plugin>>threads>>raw));
  CAPTURE(file,plugin,threads,raw);
  const bool movie=file.rfind("movie",0)==0;
  auto ctx=owner(heif_context_alloc(),heif_context_free);
  check_ok(heif_context_read_from_file(ctx.get(),file.c_str(),nullptr));
  auto opts=owner(heif_decoding_options_alloc(),heif_decoding_options_free);
  opts->decoder_id=plugin=="auto" ? nullptr : plugin.c_str();
  opts->num_codec_threads=threads;
  opts->ignore_sequence_editlist=raw;
  opts->output_image_nclx_profile_passthrough=1;
  std::ofstream out("decoded",std::ios::binary);
  if(!movie) {
    heif_image_handle* h=nullptr;
    check_ok(heif_context_get_primary_image_handle(ctx.get(),&h));
    auto handle=owner(h,heif_image_handle_release);
    heif_image* img=nullptr;
    check_ok(heif_decode_image(h,&img,heif_colorspace_undefined,heif_chroma_undefined,opts.get()));
    auto pic=owner(img,heif_image_release);
    dump(img,out,false);
  }else{
    auto track=owner(heif_context_get_track(ctx.get(),0),heif_track_release);
    for(unsigned i=0;;i++){
      REQUIRE(i<100);
      heif_image* img=nullptr;
      auto err=heif_track_decode_next_image(track.get(),&img,heif_colorspace_undefined,heif_chroma_undefined,opts.get());
      if(err.code==heif_error_End_of_sequence)break;
      check_ok(err);
      auto pic=owner(img,heif_image_release);
      dump(img,out,true);
    }
  }
  REQUIRE(out.good());
}

TEST_CASE("budget jpeg mock") {
  std::string file;
  std::ifstream req("request");
  REQUIRE(bool(req >> file));
  start_mock_decoder(no_output);
  auto ctx = owner(heif_context_alloc(), heif_context_free);
  check_ok(heif_context_read_from_file(ctx.get(), file.c_str(), nullptr));
  auto track = owner(heif_context_get_track(ctx.get(), 0), heif_track_release);
  heif_image* out = nullptr;
  auto err = heif_track_decode_next_image(track.get(), &out, heif_colorspace_undefined,
                                         heif_chroma_undefined, nullptr);
  REQUIRE(err.code == heif_error_Invalid_input);
  REQUIRE(err.subcode == heif_suberror_Security_limit_exceeded);
  REQUIRE(out == nullptr);
  std::ofstream("pushes") << mock_num_pushed;
}
