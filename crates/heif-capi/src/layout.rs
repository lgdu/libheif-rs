// SPDX-License-Identifier: LGPL-3.0-or-later
//! Cross-check Rust objects shared with C against the installed-header probe.

use super::limits::Limits;
use super::options::{Color, ColorExt, Options, Profile};
use super::reader::{RangeResult, Reader};
use super::{Error, InitParams, heif_error_success};
use std::mem::{align_of, align_of_val, offset_of, size_of, size_of_val};

const LAYOUT: &str = include_str!("../../../docs/c-abi-layout.csv");

fn check(name: &str, size: usize, align: usize, offset: Option<usize>) {
    // Only the declaration column may contain commas (callback signatures).
    let (kind, tail) = LAYOUT
        .lines()
        .skip(1)
        .filter_map(|row| row.split_once(','))
        .find_map(|(kind, columns)| {
            let (key, tail) = columns.split_once(',')?;
            (key == name).then_some((kind, tail))
        })
        .unwrap_or_else(|| panic!("missing C ABI entry for {name}"));
    let mut fields = tail.rsplitn(5, ',');
    assert_eq!(fields.next(), Some(""), "{name}");
    let c_offset = fields.next().unwrap();
    let c_align = fields.next().unwrap().parse::<usize>().unwrap();
    let c_size = fields.next().unwrap().parse::<usize>().unwrap();
    assert_eq!((size, align), (c_size, c_align), "{name}");
    if let Some(byte) = offset {
        assert!(matches!(kind, "field" | "callback"), "{name}");
        assert_eq!(byte, c_offset.parse::<usize>().unwrap(), "{name}");
    } else {
        assert_eq!((kind, c_offset), ("struct", ""), "{name}");
    }
}

macro_rules! record {
    ($name:literal, $ty:ty, $instance:expr, $($field:ident $(=> $label:ident)?),+ $(,)?) => {{
        check($name, size_of::<$ty>(), align_of::<$ty>(), None);
        let item: &$ty = &$instance;
        $(
            check(
                concat!($name, ".", record!(@key $field $($label)?)),
                size_of_val(&item.$field),
                align_of_val(&item.$field),
                Some(offset_of!($ty, $field)),
            );
        )+
    }};
    (@key $field:ident) => { stringify!($field) };
    (@key $field:ident $label:ident) => { stringify!($label) };
}

#[test]
fn public_read_structs_match_c_size_alignment_and_offsets() {
    record!(
        "heif_error",
        Error,
        heif_error_success,
        code,
        subcode,
        message
    );
    record!(
        "heif_init_params",
        InitParams,
        InitParams { version: 0 },
        version
    );
    record!(
        "heif_color_conversion_options_ext",
        ColorExt,
        ColorExt::default(),
        version,
        alpha_composition_mode,
        background_red,
        background_green,
        background_blue,
        secondary_background_red,
        secondary_background_green,
        secondary_background_blue,
        checkerboard_square_size,
    );
    record!(
        "heif_color_profile_nclx",
        Profile,
        Profile::default(),
        version,
        color_primaries,
        transfer_characteristics,
        matrix_coefficients,
        full_range_flag,
        color_primary_red_x,
        color_primary_red_y,
        color_primary_green_x,
        color_primary_green_y,
        color_primary_blue_x,
        color_primary_blue_y,
        color_primary_white_x,
        color_primary_white_y,
    );
    record!(
        "heif_reader",
        Reader,
        Reader::default(),
        reader_api_version,
        get_position,
        read,
        seek,
        wait_for_file_size,
        request_range,
        preload_range_hint,
        release_file_range,
        release_error_msg,
    );
    record!(
        "heif_reader_range_request_result",
        RangeResult,
        RangeResult::default(),
        status,
        range_end,
        reader_error_code,
        reader_error_msg,
    );
    record!(
        "heif_security_limits",
        Limits,
        Limits::default(),
        version,
        max_image_size_pixels,
        max_number_of_tiles,
        max_bayer_pattern_pixels,
        max_items,
        max_color_profile_size,
        max_memory_block_size,
        max_components,
        max_iloc_extents_per_item,
        max_size_entity_group,
        max_children_per_box,
        max_total_memory,
        max_sample_description_box_entries,
        max_sample_group_description_box_entries,
        max_sequence_frames,
        max_number_of_file_brands,
        max_bad_pixels,
        max_iso23001_17_pixel_size_bytes,
        parent,
    );
    let options = Options::default();
    record!(
        "heif_color_conversion_options",
        Color,
        options.color_conversion_options,
        version,
        down => preferred_chroma_downsampling_algorithm,
        up => preferred_chroma_upsampling_algorithm,
        only_preferred => only_use_preferred_chroma_algorithm,
    );
    record!(
        "heif_decoding_options",
        Options,
        options,
        version,
        ignore_transformations,
        start_progress,
        on_progress,
        end_progress,
        progress_user_data,
        convert_hdr_to_8bit,
        strict_decoding,
        decoder_id,
        color_conversion_options,
        cancel_decoding,
        color_conversion_options_ext,
        ignore_sequence_editlist,
        output_image_nclx_profile,
        num_library_threads,
        num_codec_threads,
        autocorrect_broken_input,
        output_image_nclx_profile_passthrough,
    );
}
