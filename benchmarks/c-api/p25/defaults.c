// SPDX-License-Identifier: LGPL-3.0-or-later
// Read only initialized fields. Never compare addresses, inactive unions or padding.
#define _GNU_SOURCE
#include "../provider.h"
#include <libheif/heif.h>
#include <libheif/heif_sequences.h>
#include <stdio.h>
#include <string.h>
#include <libheif/heif_plugin.h>

#define FIELD(type, p, field) printf(#type "," #field ",%lld\n", (long long)(p)->field)
#define POINTER(type, p, field) printf(#type "," #field ",%s\n", (p)->field ? "set" : "null")
#define COLOUR(type, p) do { \
    const heif_color_conversion_options *v = &(p)->color_conversion_options; \
    printf(#type ",color_conversion_options,%u/%d/%d/%u\n", v->version, \
        (int)v->preferred_chroma_downsampling_algorithm, (int)v->preferred_chroma_upsampling_algorithm, \
        v->only_use_preferred_chroma_algorithm); \
} while (0)

static void defaults(void) {
    heif_color_conversion_options c = { .version = 1 };
    heif_color_conversion_options_set_defaults(&c);
    FIELD(heif_color_conversion_options, &c, preferred_chroma_downsampling_algorithm);
    FIELD(heif_color_conversion_options, &c, preferred_chroma_upsampling_algorithm);
    FIELD(heif_color_conversion_options, &c, only_use_preferred_chroma_algorithm);
    heif_color_conversion_options_ext *x = heif_color_conversion_options_ext_alloc();
    assert(x && x->version == 1);
#define BACKGROUND(f) FIELD(heif_color_conversion_options_ext, x, f)
    BACKGROUND(alpha_composition_mode);
    BACKGROUND(background_red);
    BACKGROUND(background_green);
    BACKGROUND(background_blue);
    BACKGROUND(secondary_background_red);
    BACKGROUND(secondary_background_green);
    BACKGROUND(secondary_background_blue);
    BACKGROUND(checkerboard_square_size);
    heif_color_conversion_options_ext_free(x);

    heif_decoding_options *d = heif_decoding_options_alloc();
    assert(d && d->version == 10);
#define DECODE(f) FIELD(heif_decoding_options, d, f)
#define CALLBACK(f) POINTER(heif_decoding_options, d, f)
    DECODE(ignore_transformations);
    CALLBACK(start_progress);
    CALLBACK(on_progress);
    CALLBACK(end_progress);
    CALLBACK(progress_user_data);
    DECODE(convert_hdr_to_8bit);
    DECODE(strict_decoding);
    CALLBACK(decoder_id);
    COLOUR(heif_decoding_options, d);
    CALLBACK(cancel_decoding);
    CALLBACK(color_conversion_options_ext);
    DECODE(ignore_sequence_editlist);
    CALLBACK(output_image_nclx_profile);
    DECODE(num_library_threads);
    DECODE(num_codec_threads);
    DECODE(autocorrect_broken_input);
    DECODE(output_image_nclx_profile_passthrough);
    heif_decoding_options_free(d);

    heif_encoding_options *e = heif_encoding_options_alloc();
    assert(e);
    POINTER(heif_encoding_options, e, output_nclx_profile);
    COLOUR(heif_encoding_options, e);
    heif_encoding_options_free(e);

    heif_sequence_encoding_options *s = heif_sequence_encoding_options_alloc();
    assert(s && s->version == 3);
    POINTER(heif_sequence_encoding_options, s, output_nclx_profile);
    COLOUR(heif_sequence_encoding_options, s);
    FIELD(heif_sequence_encoding_options, s, gop_structure);
    FIELD(heif_sequence_encoding_options, s, keyframe_distance_min);
    FIELD(heif_sequence_encoding_options, s, keyframe_distance_max);
    FIELD(heif_sequence_encoding_options, s, content_kind);
    heif_sequence_encoding_options_release(s);
}

static void limits(void) {
    heif_context *ctx = heif_context_alloc();
    assert(ctx);
    const heif_security_limits *g = heif_get_global_security_limits();
    const heif_security_limits *z = heif_get_disabled_security_limits();
    const heif_security_limits *p = heif_context_get_security_limits(ctx);
    assert(g && z && p);
#define LIMIT(f) do { \
    assert(g->f == p->f && !z->f); \
    printf("heif_security_limits," #f ",%llu/%llu/%llu\n", \
        (unsigned long long)g->f, (unsigned long long)p->f, (unsigned long long)z->f); \
} while (0)
    LIMIT(max_image_size_pixels);
    LIMIT(max_number_of_tiles);
    LIMIT(max_bayer_pattern_pixels);
    LIMIT(max_items);
    LIMIT(max_color_profile_size);
    LIMIT(max_memory_block_size);
    LIMIT(max_components);
    LIMIT(max_iloc_extents_per_item);
    LIMIT(max_size_entity_group);
    LIMIT(max_children_per_box);
    LIMIT(max_total_memory);
    LIMIT(max_sample_description_box_entries);
    LIMIT(max_sample_group_description_box_entries);
    LIMIT(max_sequence_frames);
    LIMIT(max_number_of_file_brands);
    LIMIT(max_bad_pixels);
    LIMIT(max_iso23001_17_pixel_size_bytes);
    printf("heif_security_limits,parent,%d/%d/%d\n", !!g->parent, !!p->parent, !!z->parent);
    heif_context_free(ctx);
}

static void storage(heif_compression_format format, const char *id) {
    heif_encoder *enc = NULL;
    assert(!heif_context_get_encoder_for_format(NULL, format, &enc).code && enc);
    const heif_encoder_parameter *const *p = heif_encoder_list_parameters(enc);
    assert(p && p[0] && !p[1]);
    const char *name = heif_encoder_parameter_get_name(p[0]);
    assert(!strcmp(name, "interleave") && p[0]->version == 2);
    assert(p[0]->type == heif_encoder_parameter_type_string && heif_encoder_has_default(enc, name));
    assert(!strcmp(p[0]->string.default_value, "planar") && !p[0]->string.valid_values);
    const char *const *values = &name;
    assert(!heif_encoder_parameter_get_valid_string_values(p[0], &values).code && !values);
    values = &name;
    assert(!heif_encoder_parameter_string_valid_values(enc, name, &values).code && !values);
    char text[32] = {0};
    heif_error tests[] = {
        heif_encoder_set_parameter(enc, name, "planar"),
        heif_encoder_set_parameter_string(enc, name, "planar"),
        heif_encoder_set_parameter(enc, name, "packed"),
        heif_encoder_set_parameter_string(enc, name, "packed"),
        heif_encoder_get_parameter(enc, name, text, sizeof text),
        heif_encoder_get_parameter_string(enc, name, text, sizeof text),
        heif_encoder_set_parameter_string(enc, "x265:crf", "20"),
        heif_encoder_get_parameter_string(enc, "chroma", text, sizeof text)
    };
    printf("%s,%s,%s", id, name, p[0]->string.default_value);
    for (size_t i = 0; i < sizeof tests / sizeof *tests; i++) {
        printf(" %d/%d", tests[i].code, tests[i].subcode);
    }
    puts("");
    heif_encoder_release(enc);
}

int main(int argc, char **argv) {
    assert(argc == 2 || argc == 3);
    check_provider((const void *)heif_decoding_options_alloc, argv[1]);
    assert(!heif_init(NULL).code);
    defaults();
    limits();
    storage(heif_compression_mask, "mask");
    if (argc == 3) storage(heif_compression_uncompressed, "uncompressed");
    heif_deinit();
    return 0;
}
