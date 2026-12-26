// SPDX-License-Identifier: LGPL-3.0-or-later
//! Cross-check Rust objects shared with C against the installed-header probe.

use super::limits::Limits;
use super::options::{Color, ColorExt, Options, Profile};
use super::reader::{RangeResult, Reader};
use super::{Error, InitParams, heif_error_success};
use std::mem::{align_of, align_of_val, offset_of, size_of, size_of_val};

const LAYOUT: &str = include_str!("../../../docs/c-abi-layout.csv");

pub(crate) fn check(name: &str, size: usize, align: usize, offset: Option<usize>) {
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

#[test]
fn item_and_profile_layouts_match_the_original_headers() {
    use super::metadata::{ClockInfo, Timestamp, UserDescription};
    use super::profiles::{Ambient, ContentLight, DecodedMastering, Mastering};
    use super::relations::{DepthInfo, Tiling};
    record!(
        "heif_image_tiling",
        Tiling,
        Tiling::default(),
        version,
        num_columns,
        num_rows,
        tile_width,
        tile_height,
        image_width,
        image_height,
        top_offset,
        left_offset,
        number_of_extra_dimensions,
        extra_dimension_size
    );
    record!(
        "heif_depth_representation_info",
        DepthInfo,
        DepthInfo::default(),
        version,
        has_z_near,
        has_z_far,
        has_d_min,
        has_d_max,
        z_near,
        z_far,
        d_min,
        d_max,
        depth_representation_type,
        disparity_reference_view,
        depth_nonlinear_representation_model_size,
        depth_nonlinear_representation_model
    );
    record!(
        "heif_tai_clock_info",
        ClockInfo,
        ClockInfo::default(),
        version,
        time_uncertainty,
        clock_resolution,
        clock_drift_rate,
        clock_type
    );
    record!(
        "heif_tai_timestamp_packet",
        Timestamp,
        Timestamp::default(),
        version,
        tai_timestamp,
        synchronization_state,
        timestamp_generation_failure,
        timestamp_is_modified
    );
    record!(
        "heif_property_user_description",
        UserDescription,
        UserDescription::default(),
        version,
        lang,
        name,
        description,
        tags
    );
    record!(
        "heif_content_light_level",
        ContentLight,
        ContentLight::default(),
        max_content_light_level,
        max_pic_average_light_level
    );
    record!(
        "heif_mastering_display_colour_volume",
        Mastering,
        Mastering::default(),
        display_primaries_x,
        display_primaries_y,
        white_point_x,
        white_point_y,
        max_display_mastering_luminance,
        min_display_mastering_luminance
    );
    record!(
        "heif_decoded_mastering_display_colour_volume",
        DecodedMastering,
        DecodedMastering::default(),
        display_primaries_x,
        display_primaries_y,
        white_point_x,
        white_point_y,
        max_display_mastering_luminance,
        min_display_mastering_luminance
    );
    record!(
        "heif_ambient_viewing_environment",
        Ambient,
        Ambient::default(),
        ambient_illumination,
        ambient_light_x,
        ambient_light_y
    );
}

#[test]
fn public_encoding_structs_match_c_size_alignment_and_offsets() {
    use crate::encode::{options::EncodingOptions, write::Writer};
    record!("heif_encoding_options",EncodingOptions,EncodingOptions::default(),version,
        save_alpha=>save_alpha_channel,mac_compat=>macOS_compatibility_workaround,
        save_both=>save_two_colr_boxes_when_ICC_and_nclx_available,output_nclx_profile,
        no_nclx=>macOS_compatibility_workaround_no_nclx_profile,image_orientation,color_conversion_options,
        prefer_short=>prefer_uncC_short_form,unci_parameters);
    record!(
        "heif_writer",
        Writer,
        Writer::default(),
        writer_api_version,
        write
    );
}

/// ABI checks for nested, versioned callback tables. Infer the member type
/// without constructing an instance or calling a foreign function.
pub(crate) fn member<T, F>(name: &str, offset: usize, _: fn(&T) -> &F) {
    check(name, size_of::<F>(), align_of::<F>(), Some(offset));
}
macro_rules! fields {
    ($name:literal, $ty:ty, $($label:ident => $($path:ident).+),+ $(,)?) => {{
        $crate::layout::check($name, std::mem::size_of::<$ty>(), std::mem::align_of::<$ty>(), None);
        $(
            $crate::layout::member(concat!($name, ".", stringify!($label)),
                std::mem::offset_of!($ty, $($path).+), |v: &$ty| &v.$($path).+);
        )+
    }}
}
pub(crate) use fields;

#[test]
fn homogeneous_structs() {
    fn array<T, const N: usize>(name: &str, labels: [&str; N]) {
        check(name, size_of::<[T; N]>(), align_of::<[T; N]>(), None);
        for (index, field) in labels.into_iter().enumerate() {
            check(
                &format!("{name}.{field}"),
                size_of::<T>(),
                align_of::<T>(),
                Some(index * size_of::<T>()),
            );
        }
    }
    array::<f32, 2>("heif_complex32", ["real", "imaginary"]);
    array::<f64, 2>("heif_complex64", ["real", "imaginary"]);
    array::<u32, 2>("heif_bad_pixel", ["row", "column"]);
    array::<u32, 2>("heif_sample_aux_info_type", ["type", "parameter"]);
    array::<i32, 1>(
        "heif_decoder_plugin_compressed_format_description",
        ["format"],
    );
    array::<f64, 5>(
        "heif_camera_intrinsic_matrix",
        [
            "focal_length_x",
            "focal_length_y",
            "principal_point_x",
            "principal_point_y",
            "skew",
        ],
    );
}
