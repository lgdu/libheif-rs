/* SPDX-License-Identifier: LGPL-3.0-or-later
 * Pack the Linux shared SDK's usual still-image working set into adjacent
 * pages. Each pattern matches input sections, without overriding alignment,
 * garbage collection or visibility. Inlining and other spellings simply
 * leave the unmatched code in the linker's normal .text output. Numbers
 * in Rust v0 path components are identifier lengths. No compiler hashes
 * or image-dependent ordering files are required.
 */
/* Put the reader's constant vectors and jump tables next to the dynamic
   linker's read-only tables. Leave exception data in its normal section. */
SECTIONS {
  .rodata.heif_still : {
    *(.rodata.cst* .rodata.*heif*6limits* .rodata.*heif*4item*
      .rodata.*heif*5color* .rodata.*heif*4hevc* .rodata.*heif*6decode*)
  }
}
INSERT AFTER .rela.plt;

SECTIONS {
  .text.heif_still : {
    /* The ELF loader calls frame_dummy and Rust's process-argument hook
       on every load. Keep them near .init instead of faulting a page near
       the end of the library just for the argument hook. */
    *crtbegin*.o(.text)
    /* The two optional encoder adapters have tiny finalizers. */
    *-runtime.o(.text.exit)
    *(.text.*ARGV_INIT_ARRAY*init_wrapper* .text.heif_get_version* .text.heif_init .text.heif_deinit)
    /* Lifetime, input, directory and image access. */
    *(.text.heif_context_alloc .text.heif_context_free
      .text.heif_context_read_from_memory* .text.heif_context_read_from_file
      .text.heif_context_get_primary* .text.heif_context_get_image_handle
      .text.heif_context_set_max_decoding_threads .text.heif_item_get_item_type
      .text.heif_image_handle_get_width .text.heif_image_handle_get_height
      .text.heif_image_handle_get_item_id .text.heif_image_handle_get_*pixel* .text.heif_image_handle_release
      .text.heif_decoding_options* .text.heif_decode_image .text.heif_image_get_plane*
      .text.heif_image_get_width .text.heif_image_get_height .text.heif_image_get_bits*
      .text.heif_image_get_chroma_format
      .text.heif_image_release)
    *(.text.*heif*7context*Context4read* .text.*heif*7context*6Handle*
      .text.*heif*7context*Document* .text.*heif*7context*acquire*
      .text.*core*ptr*drop*heif*7context*
      .text.*core*ptr*drop*heif*6limits*
      .text.*heif*6limits*6Limits* .text.*heif*6limits*6Budget* .text.*heif*7options*
      .text.*heif*7plugins*registry* .text.*heif*7plugins*lifecycle* .text.*heif*7plugins*select*
      .text.*core*ptr*drop*7plugins*Registration*
      .text.*heif*8metadata*items4item* .text.*heif*8metadata*attach_decoded*
      .text.*heif*8profiles* .text.*heif*8warnings* .text.*heif*9container*8Settings*display*
      .text.*core*ptr*drop*heif*9container*8Settings*
      .text.*heif*annotations*6attach* .text.*heif*annotations*7pending*)
    *(.text.*heif_core5boxes* .text.*heif_core*file_type* .text.*heif_core*coded_pixel_limit*
      .text.*heif_core*4item*8metadata* .text.*heif_core*4item*picture_metadata*
      .text.*heif_core*4item*required* .text.*heif_core*4item*unique*
      .text.*heif_core*4item*Location* .text.*heif_core*4item*read_item_data*
      .text.*heif_core*4item*PrimaryItem*resolve* .text.*heif_core*4item*PrimaryItem*properties*
      .text.*heif_core*GridProperties* .text.*heif_core*HdrMetadata*
      .text.*heif_core*ImageIndex*parse* .text.*heif_core*ImageIndex*read_meta*
      .text.*heif_core*ImageIndex*4item* .text.*heif_core*ImageIndex*resolve*
      .text.*heif_core*ImageIndex*auxiliary_ids* .text.*heif_core*ImageIndex*alpha*
      .text.*heif_core*ImageIndex*uses_mask* .text.*heif_core*ImageIndex*validate_miaf*
      .text.*heif_core*ImageIndex*associated_properties* .text.*heif_core*ImageIndex*visit_extents*
      .text.*heif_core*ImageIndex*coded_transforms* .text.*heif_core*ImageIndex*is_nested_derived*)
    /* Plane visitor, adapters and colour conversion. */
    *(.text.*heif*5image*decode_image* .text.*heif*5image*set_profiles*
      .text.*heif*5image*7Channel* .text.*heif*5Image*3new* .text.*heif*6decode*inspect*
      .text.*heif*6decode*describe* .text.*heif*6decode*parse_index*
      .text.*heif*6decode*coded_format* .text.*heif*6decode*4pack* .text.*heif*6decode*7resolve*
      .text.*heif6decode6output6planes .text.*with_tile*heif6decode6output*
      .text.*with_packet*heif6decode6output* .text.*heif*6decode*6output*6render*
      .text.*heif*6decode*6output*6packed* .text.*heif*6decode*6output*Plane*try_from*
      .text.*heif*6decode*6output*OutputSpec*check*
      .text.*heif_heic*4hevc*4Bits* .text.*heif_heic*4hevc*check*
      .text.*heif_avif*3av1* .text.*heif*aperture*
      .text.*heif*check_brand* .text.*heif*prepare_coded*
      .text.*heif*native*Decoder*3new* .text.*heif*native*Decoder*4push*
      .text.*heif*native*Decoder*borrow* .text.*heif*native*Borrowed*6Planes*
      .text.*heif*native*Borrowed*4view* .text.*heif*native*Decoder*4drop*
      .text.*heif*native*6Queued*4drop*
      .text.*heif*4rgba*alpha_index* .text.*heif*4rgba*alpha_items*
      .text.*heif*item_planes*borrowable* .text.*heif*item_planes*checked_profile*
      .text.*heif_pixels*ItemPlaneOptions*valid* .text.*heif_pixels*5color*3row*
      .text.*heif_pixels*5color*limited_blocks*
      .text.*heif_pixels*5color*full_row* .text.*heif_pixels*5color*rgb_with_profile*
      .text.*heif_pixels*PlaneView*color* .text.*heif_pixels*PlaneView*to_avif_rgb8*
      .text.*heif_pixels*PlanarInfo* .text.*heif_pixels*source_color*)
    /* Plane validation, quarter turns and odd clean apertures use the
       ordinary reader but do not need the tiled-image worker code. */
    *(.text.*heif_heic*4grid*5still* .text.*heif_heic*item_planes*decode_transformed_rgb8*
      .text.*core*array*drain*heif_heic*4grid*6rotate*
      .text.*heif_pixels*5color*tile_row* .text.*heif_pixels*PlaneView*tile*
      .text.*heif_pixels*5color*tile_pair* .text.*core*slice*index_mut*heif_pixels*
      .text.__udivti3)
    /* Rust runtime support and common drop glue. */
    *(.text.*__rust*alloc* .text.*__rdl*alloc* .text.*alloc*exchange_malloc*
      .text.*raw_vec*finish_grow* .text.*raw_vec*grow_one*heif_core*
      .text.*raw_vec*heif_core*grow_one*
      .text.*raw_vec*RawVecInner* .text.*alloc*sync*arcinner* .text.*alloc*sync*9drop_slow*
      .text.*alloc*boxed*box_new* .text.*btree*IntoIter*CString*dying_next*
      .text.*btree*IntoIterm*Vec*dying_next*
      .text.*alloc*vec*5image*components*4drop* .text.*core*ptr*drop*ImageIndex*
      .text.*core*ptr*drop*5image* .text.*core*flatten*Group*edges*4next*
      .text.*std*6getenv* .text.*std*thread_local* .text.*core*try_process*
      .text.*core*ffi*CStr* .text.*std_detect* .text.*core_arch*xgetbv*
      .text.*std*thread*current* .text.*std*thread*Thread*3new* .text.*std*3env*
      .text.*std*4sync*once*futex* .text.*drop*std*once_lock* .text.*std*once*4Nclx*
      .text.*std*LazyKey* .text.*std*Condvar*notify*)
    /* AV1 packet validation and plane conversion. */
    /* dav1d.o is the small heif-avif C adapter. The decoder itself is
       a separate system DSO with its original layout. */
    *dav1d.o(.text)
    *(.text.*core*ptr*drop*6output*6Output*)
    *(.text.*heif_core3av1* .text.*heif_avif*6config* .text.*heif_avif*av1_config*
      .text.*heif_avif6native*6Planes* .text.*heif_avif*native*finish*6output*
      .text.*heif_avif*native*checked_planes* .text.*heif_pixels*PlaneView*3row*
      .text.*heif_pixels*color*float_row* .text.*raw_vec*6output*5Plane*grow_one*)
    /* Tiled images reuse the ordinary directory and plane code above. */
    *(.text.heif_image_handle_get_grid* .text.*heif*5tiles*4Grid*4read*
      .text.*heif*5tiles*Geometry*3new*
      .text.*heif*5image*6packed* .text.*heif*6decode*strict_grid*
      .text.*heif*8metadata5index* .text.*heif*reader*selected_inputs*
      .text.*heif_core*ImageIndex*grid* .text.*heif_core*ImageIndex*raw_item_data*
      .text.*heif_core*ImageIndex*read_references* .text.*heif_core*5Group5edges
      .text.*heif_core*4grid*4Grid* .text.*heif_core*4grid*dimensions*
      .text.*heif_core*4grid*presented* .text.*core*ptr*drop*4grid*Grid*)
    /* Keep the setup and teardown for scoped grid workers together.
       The serial reader above also works without these pages. */
    *(.text.*std*stack_overflow*make_handler* .text.*std*thread*spawnhook*
      .text.*std*thread*Packet*heif* .text.*std*thread*JoinInner*heif*
      .text.*std*4sync*mutex*Mutex* .text.*core*drop_in_place*boxed*FnOnce*Output*
      .text.*std*thread*scoped*ScopeData* .text.*std*thread*6Thread*
      .text.*alloc*IntoIter*ScopedJoinHandle*heif*
      .text.*std*DlsymWeak*initialize* .text.*std*rust_begin_short_backtrace*4grid*render_grid_checked*
      .text.*std*rust_begin_short_backtrace*4grid*stage*
      .text.*core*smallsort*insertion_sort_shift_left*heif*)
    *(.text.*heif_*4grid*render_grid_checked* .text.*heif_*4grid*strict*
      .text.*heif_*4grid*Transform*3new*
      .text.*heif_*4grid*canvas* .text.*heif_*grid_format* .text.*heif_*tile_format*
      .text.*heif_*4grid*stage* .text.*heif_*4grid*needs_full_chroma*
      .text.*heif_*6native*4Nclx*
      .text.*heif_*4grid*4Band* .text.*core*ptr*drop*4grid*6Canvas*
      .text.*core*ptr*drop*heif*6native*owned* .text.*std*Mutex*try_lock*
      .text.*heif_pixels*complete_page_range*
      .text.*btree*SetValZST*insert* .text.*btree*SetValZST*dying_next*
      .text.*btree*Entry*or_default* .text.*btree*IntoItermy*dying_next*)
    /* Keep callback input and the additional transformed and auxiliary
       paths near the reader, after the common memory and file paths. */
    *(.text.*heif_*4grid*Canvas*tile* .text.heif_context_read_from_reader
      .text.*heif*6decode*6output*6planes*)
  }
}
INSERT BEFORE .text;
