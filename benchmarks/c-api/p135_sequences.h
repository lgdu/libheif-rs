// SPDX-License-Identifier: LGPL-3.0-or-later
static void string_result(const char *value) {
    printf(" [%s]", value ? value : "-");
    if (value)
        heif_string_release(value);
}

static void samples(void) {
    heif_image *im = picture(0, 0);
    heif_raw_sequence_sample *s = heif_raw_sequence_sample_alloc();
    const char *values[] = {"first", "second", "", NULL};
    for (int i = 0; i < 4; i++) {
        heif_image_set_gimi_sample_content_id(im, values[i]);
        heif_raw_sequence_sample_set_gimi_sample_content_id(s, values[i]);
        printf("gimi-%d", i);
        string_result(heif_image_get_gimi_sample_content_id(im));
        string_result(heif_raw_sequence_sample_get_gimi_sample_content_id(s));
        puts("");
    }
    assert(!heif_raw_sequence_sample_has_tai_timestamp(s));
    assert(!heif_raw_sequence_sample_get_tai_timestamp(s));
    heif_tai_timestamp_packet *ts = heif_tai_timestamp_packet_alloc();
    for (int v = 0; v < 3; v++) {
        ts->version = v;
        ts->tai_timestamp = 80000 + v;
        ts->timestamp_is_modified = 1;
        heif_raw_sequence_sample_set_tai_timestamp(s, ts);
        ts->tai_timestamp = 9999;
        const heif_tai_timestamp_packet *copy = heif_raw_sequence_sample_get_tai_timestamp(s);
        assert(copy && heif_raw_sequence_sample_has_tai_timestamp(s));
        printf("tai-%d %d %llu %d\n", v, copy->version, (unsigned long long)copy->tai_timestamp,
               copy->timestamp_is_modified);
    }
    heif_tai_timestamp_packet_release(ts);
    size_t n = 0;
    uint8_t input[5] = {2, 3, 4, 5, 6};
    OK(heif_raw_sequence_sample_set_data(s, input, sizeof input));
    input[1] = 99;
    const uint8_t *first = heif_raw_sequence_sample_get_data(s, &n);
    assert(n == 5 && first[1] == 3);
    OK(heif_raw_sequence_sample_set_data(s, blob, 2));
    assert(!memcmp(heif_raw_sequence_sample_get_data(s, &n), blob, 2) && n == 2);
    OK(heif_raw_sequence_sample_set_data(s, blob, 0));
    printf("replace %zu\n", heif_raw_sequence_sample_get_data_size(s));
    heif_raw_sequence_sample_release(s);
    heif_image_release(im);
    heif_context *c = heif_context_alloc();
    printf("empty %d %u %llu\n", heif_context_has_sequence(c), heif_context_get_sequence_timescale(c),
           (unsigned long long)heif_context_get_sequence_duration(c));
    heif_context_set_sequence_timescale(c, UINT32_MAX);
    printf("clock-limit %u\n", heif_context_get_sequence_timescale(c));
    heif_context_free(c);
}

static void references(heif_track *t, uint32_t id) {
    uint32_t types[16], targets[16];
    size_t n = heif_track_get_number_of_track_reference_types(t);
    assert(n <= 16);
    if (n)
        heif_track_get_track_reference_types(t, types);
    printf("edges-%u %zu", id, n);
    for (size_t j = 0; j < n; j++) {
        size_t num = heif_track_get_number_of_track_reference_of_type(t, types[j]);
        assert(num <= 16 && heif_track_get_references_from_track(t, types[j], targets) == num);
        printf(" %08x", types[j]);
        for (size_t k = 0; k < num; k++)
            printf(".%u", targets[k]);
    }
    for (size_t cap = 0; cap <= 2; cap++) {
        size_t count = heif_track_find_referring_tracks(t, TAG("cdsc"), targets, cap);
        assert(count <= cap);
        printf(" /%zu", count);
        for (size_t j = 0; j < count; j++)
            printf(".%u", targets[j]);
    }
    puts("");
}

static void open_tracks(heif_context *c, int mode, heif_track **tracks) {
    heif_context_set_unif(c, 1);
    if (mode != 6)
        heif_context_set_sequence_timescale(c, 1000);
    heif_context_set_number_of_sequence_repetitions(c, mode == 5 ? 2 : 1);
    heif_track_options *o = heif_track_options_alloc();
    heif_track_options_set_interleaved_sample_aux_infos(o, mode == 5);
    heif_track_options_set_timescale(o, 1000);
    heif_track_options_set_gimi_track_id(o, "old");
    heif_track_options_set_gimi_track_id(o, "film");
    heif_tai_clock_info *clock = heif_tai_clock_info_alloc();
    clock->clock_resolution = 3;
    RC("no-clock",
       heif_track_options_enable_sample_tai_timestamps(o, NULL, heif_sample_aux_info_presence_optional));
    OK(heif_track_options_enable_sample_tai_timestamps(o, clock, heif_sample_aux_info_presence_mandatory));
    OK(heif_track_options_enable_sample_tai_timestamps(o, NULL, heif_sample_aux_info_presence_none));
    clock->clock_resolution = 11;
    if (mode != 6) {
        OK(heif_track_options_enable_sample_tai_timestamps(o, clock, heif_sample_aux_info_presence_optional));
        heif_track_options_enable_sample_gimi_content_ids(o, heif_sample_aux_info_presence_optional);
    }
    heif_sequence_encoding_options *so = heif_sequence_encoding_options_alloc();
    so->gop_structure = heif_sequence_gop_structure_intra_only;
    so->save_alpha_channel = 1;
    heif_track_type handler = mode == 4 ? heif_track_type_video : heif_track_type_image_sequence;
    OK(heif_context_add_visual_sequence_track(c, 64, 64, handler, o, so, &tracks[0]));
    heif_sequence_encoding_options_release(so);
    heif_track_options_set_gimi_track_id(o, "meta");
    heif_track_options_set_timescale(o, mode == 4 ? 48000 : 1000);
    OK(heif_context_add_uri_metadata_sequence_track(c, uri, o, &tracks[1]));
    heif_track_options_set_gimi_track_id(o, NULL);
    heif_track_options_enable_sample_gimi_content_ids(o, heif_sample_aux_info_presence_none);
    OK(heif_track_options_enable_sample_tai_timestamps(o, NULL, heif_sample_aux_info_presence_none));
    OK(heif_context_add_uri_metadata_sequence_track(c, "urn:other", o, &tracks[2]));
    heif_track_options_release(o);
    heif_tai_clock_info_release(clock);
    for (int j = 1; j <= 2; j++)
        heif_track_add_reference_to_track(tracks[j], TAG("cdsc"), tracks[0]);
    heif_track_add_reference_to_track(tracks[2], TAG("hint"), tracks[1]);
    heif_track_add_reference_to_track(tracks[2], TAG("cdsc"), tracks[1]);
    heif_track_add_reference_to_track(tracks[2], TAG("cdsc"), tracks[0]);
    for (int j = 0; j < 3; j++) {
        printf("created-%d %u %08x %u %u\n", j, heif_track_get_id(tracks[j]),
               heif_track_get_track_handler_type(tracks[j]), heif_track_get_timescale(tracks[j]),
               heif_track_get_number_of_repetitions(tracks[j]));
    }
}

// Query the writer's live track objects separately from the re-opened movie.
static void author_state(heif_context *c, const char *when) {
    uint32_t ids[4];
    int n = heif_context_number_of_sequence_tracks(c);
    assert(n == 3 || n == 4);
    heif_context_get_track_ids(c, ids);
    heif_track *first = heif_context_get_track(c, 0);
    assert(first);
    printf("state-%s %u %d %d %llu %u\n", when, heif_context_get_sequence_timescale(c),
           heif_context_has_sequence(c), n, (unsigned long long)heif_context_get_sequence_duration(c),
           heif_track_get_id(first));
    heif_track_release(first);
    for (int i = 0; i < n; ++i) {
        heif_track *t = heif_context_get_track(c, ids[i]);
        assert(t);
        uint16_t w = 55, h = 44;
        heif_error size = heif_track_get_image_resolution(t, &w, &h);
        const heif_tai_clock_info *clock = heif_track_get_tai_clock_info_of_first_cluster(t);
        printf("state-%s-%u %08x %08x %d %d %u clock=%u size=%d/%d.%u.%u", when, ids[i],
               heif_track_get_track_handler_type(t), heif_track_get_sample_entry_type_of_first_cluster(t),
               heif_track_get_number_of_sample_aux_infos(t), heif_track_has_alpha_channel(t),
               heif_track_get_number_of_repetitions(t), clock ? clock->clock_resolution : 0,
               size.code, size.subcode, w, h);
        const char *text = NULL;
        heif_error result = heif_track_get_urim_sample_entry_uri_of_first_cluster(t, &text);
        printf(" uri=%d/%d", result.code, result.subcode);
        string_result(text);
        printf(" aux=%d", heif_track_get_auxiliary_info_type(t));
        string_result(heif_track_get_auxiliary_info_type_urn(t));
        puts("");
        heif_track_release(t);
    }
}

static void movie_data(heif_context *c, heif_track **tracks, heif_encoder *enc, int mode) {
    author_state(c, "start");
    heif_sequence_encoding_options *o = heif_sequence_encoding_options_alloc();
    o->gop_structure = mode == 4 ? heif_sequence_gop_structure_lowdelay : heif_sequence_gop_structure_intra_only;
    if (mode == 4) {
        o->content_kind = heif_sequence_content_kind_video;
        o->keyframe_distance_min = 1;
        o->keyframe_distance_max = 2;
    }
    o->save_alpha_channel = 1;
    for (int i = 0; i < 3; i++) {
        heif_image *im = picture(mode == 5, i);
        heif_tai_timestamp_packet *ts = heif_tai_timestamp_packet_alloc();
        ts->tai_timestamp = 42000 + i;
        heif_raw_sequence_sample *s = heif_raw_sequence_sample_alloc();
        OK(heif_raw_sequence_sample_set_data(s, blob, sizeof blob - i));
        heif_raw_sequence_sample_set_duration(s, (40 + i) * (mode == 4 ? 48 : 1));
        if (i != 1) {
            OK(heif_image_set_tai_timestamp(im, ts));
            heif_image_set_gimi_sample_content_id(im, i ? "third" : "one");
            heif_raw_sequence_sample_set_tai_timestamp(s, ts);
            heif_raw_sequence_sample_set_gimi_sample_content_id(s, i ? "second" : "A");
        }
        heif_tai_timestamp_packet_release(ts);
        if (i == 0)
            RC("encode-metadata", heif_track_encode_sequence_image(tracks[1], im, enc, o));
        OK(heif_track_encode_sequence_image(tracks[0], im, enc, o));
        heif_image_release(im);
        if (i == 0)
            author_state(c, "first");
        OK(heif_track_add_raw_sequence_sample(tracks[1], s));
        OK(heif_track_add_raw_sequence_sample(tracks[2], s));
        heif_raw_sequence_sample_release(s);
    }
    RC("end-metadata", heif_track_encode_end_of_sequence(tracks[2], enc));
    // Keep enc alive through write_to_file for the implicit drain.
    if (mode != 6)
        OK(heif_track_encode_end_of_sequence(tracks[0], enc));
    author_state(c, mode == 6 ? "pending" : "end");
    heif_sequence_encoding_options_release(o);
    for (int j = 0; j < 3; j++)
        heif_track_release(tracks[j]);
}
static void read_movie(heif_context *c, int mode) {
    uint32_t ids[16];
    int n = heif_context_number_of_sequence_tracks(c);
    assert(n > 0 && n <= 16 && heif_context_has_sequence(c));
    heif_context_get_track_ids(c, ids);
    heif_track *def = heif_context_get_track(c, 0);
    assert(def && !heif_context_get_track(c, 0xffffffffu));
    printf("movie %u %llu %d %u\n", heif_context_get_sequence_timescale(c),
           (unsigned long long)heif_context_get_sequence_duration(c), n, heif_track_get_id(def));
    heif_track_release(def);
    for (int j = 0; j < n; j++) {
        uint32_t id = ids[j];
        heif_track *t = heif_context_get_track(c, id);
        assert(t);
        uint32_t type = heif_track_get_track_handler_type(t);
        printf("track-%u %08x %08x %u %u %d %d", id, type,
               heif_track_get_sample_entry_type_of_first_cluster(t), heif_track_get_timescale(t),
               heif_track_get_number_of_repetitions(t), heif_track_has_alpha_channel(t),
               heif_track_get_auxiliary_info_type(t));
        string_result(heif_track_get_auxiliary_info_type_urn(t));
        string_result(heif_track_get_gimi_track_content_id(t));
        const heif_tai_clock_info *clock = heif_track_get_tai_clock_info_of_first_cluster(t);
        printf(" clock=%u", clock ? clock->clock_resolution : 0);
        int count = heif_track_get_number_of_sample_aux_infos(t);
        heif_sample_aux_info_type aux[8];
        assert(count >= 0 && count <= 8);
        if (count)
            heif_track_get_sample_aux_info_types(t, aux);
        for (int i = 0; i < count; i++)
            printf(" %08x.%u", aux[i].type, aux[i].parameter);
        const char *u = NULL;
        heif_error e = heif_track_get_urim_sample_entry_uri_of_first_cluster(t, &u);
        printf(" uri=%d/%d", e.code, e.subcode);
        string_result(u);
        uint16_t w = 0, h = 0;
        e = heif_track_get_image_resolution(t, &w, &h);
        printf(" size=%d/%d.%u.%u\n", e.code, e.subcode, w, h);
        references(t, id);
        if (type == heif_track_type_metadata) {
            for (int i = 0; i < 8; i++) {
                heif_raw_sequence_sample *s = NULL;
                e = heif_track_get_next_raw_sequence_sample(t, &s);
                if (e.code) {
                    printf("end-%u %d %d/%d\n", id, i, e.code, e.subcode);
                    break;
                }
                size_t len;
                const uint8_t *p = heif_raw_sequence_sample_get_data(s, &len);
                assert(len <= sizeof blob && !memcmp(p, blob, len));
                const heif_tai_timestamp_packet *ts = heif_raw_sequence_sample_get_tai_timestamp(s);
                printf("packet-%u-%d %zu %u %llu", id, i, len, heif_raw_sequence_sample_get_duration(s),
                       (unsigned long long)(ts ? ts->tai_timestamp : 0));
                string_result(heif_raw_sequence_sample_get_gimi_sample_content_id(s));
                puts("");
                heif_raw_sequence_sample_release(s);
            }
        } else if (type != heif_track_type_auxiliary) {
            for (int i = 0; i < 8; i++) {
                heif_image *im = NULL;
                int packed = mode == 10 ? 3 : mode == 11 ? 4 : 0;
                heif_chroma layout = packed == 3 ? heif_chroma_interleaved_RGB :
                                      packed == 4 ? heif_chroma_interleaved_RGBA : heif_chroma_undefined;
                e = heif_track_decode_next_image(t, &im, packed ? heif_colorspace_RGB : heif_colorspace_undefined,
                                                 layout, NULL);
                if (e.code) {
                    printf("end-%u %d %d/%d\n", id, i, e.code, e.subcode);
                    break;
                }
                heif_tai_timestamp_packet *ts = NULL;
                OK(heif_image_get_tai_timestamp(im, &ts));
                uint32_t hash = 2166136261u;
                if (packed)
                    assert(heif_image_get_chroma_format(im) == layout && heif_image_has_channel(im, heif_channel_interleaved));
                for (int ch = 0; ch <= (packed ? 0 : 6); ch++) {
                    heif_channel plane = packed ? heif_channel_interleaved : (heif_channel)ch;
                    if (!heif_image_has_channel(im, plane))
                        continue;
                    size_t stride;
                    const uint8_t *p = heif_image_get_plane_readonly2(im, plane, &stride);
                    assert(p && heif_image_get_bits_per_pixel_range(im, plane) == 8);
                    for (int y = 0; y < heif_image_get_height(im, plane); y++)
                        for (int x = 0; x < heif_image_get_width(im, plane) * (packed ? packed : 1); x++)
                            hash = (hash ^ p[y * stride + x]) * 16777619u;
                }
                printf("frame-%u-%d %u %08x %llu", id, i, heif_image_get_duration(im), hash,
                       (unsigned long long)(ts ? ts->tai_timestamp : 0));
                string_result(heif_image_get_gimi_sample_content_id(im));
                puts("");
                if (ts)
                    heif_tai_timestamp_packet_release(ts);
                heif_image_release(im);
            }
        }
        heif_track_release(t);
    }
}

static void track_edges(void) {
    heif_context *c = heif_context_alloc(), *foreign = heif_context_alloc();
    heif_track *v = NULL, *m = NULL, *other = NULL;
    OK(heif_context_add_visual_sequence_track(c, 64, 64, heif_track_type_video, NULL, NULL, &v));
    OK(heif_context_add_uri_metadata_sequence_track(foreign, uri, NULL, &other));
    heif_track_options *opts = heif_track_options_alloc();
    heif_tai_clock_info *clock = heif_tai_clock_info_alloc();
    clock->clock_resolution = 55;
    OK(heif_track_options_enable_sample_tai_timestamps(opts, clock, heif_sample_aux_info_presence_mandatory));
    heif_track_options_enable_sample_gimi_content_ids(opts, heif_sample_aux_info_presence_mandatory);
    heif_track_options_set_gimi_track_id(opts, "");
    OK(heif_context_add_uri_metadata_sequence_track(c, uri, opts, &m));
    heif_track_options_release(opts);
    heif_tai_clock_info_release(clock);
    printf("before %u %08x %08x %u %u %u", heif_context_get_sequence_timescale(c),
           heif_track_get_sample_entry_type_of_first_cluster(v),
           heif_track_get_sample_entry_type_of_first_cluster(m), heif_track_get_timescale(m),
           heif_track_get_timescale(v), heif_track_get_number_of_sample_aux_infos(m));
    string_result(heif_track_get_gimi_track_content_id(m));
    const char *name = NULL;
    heif_error e = heif_track_get_urim_sample_entry_uri_of_first_cluster(m, &name);
    printf(" %d/%d", e.code, e.subcode);
    string_result(name);
    puts("");
    heif_track_add_reference_to_track(m, TAG("cdsc"), other);
    references(m, heif_track_get_id(m));
    references(v, heif_track_get_id(v));
    heif_raw_sequence_sample *raw = heif_raw_sequence_sample_alloc();
    OK(heif_raw_sequence_sample_set_data(raw, blob, sizeof blob));
    heif_raw_sequence_sample_set_duration(raw, 10);
    RC("missing-metadata", heif_track_add_raw_sequence_sample(m, raw));
    RC("non-metadata", heif_track_add_raw_sequence_sample(v, raw));
    heif_raw_sequence_sample_release(raw);
    RC("invalid-handler",
       heif_context_add_visual_sequence_track(c, 8, 8, heif_track_type_auxiliary, NULL, NULL, NULL));
    RC("no-output", heif_context_add_uri_metadata_sequence_track(c, uri, NULL, NULL));
    RC("visual-no-output",
       heif_context_add_visual_sequence_track(c, 8, 8, heif_track_type_video, NULL, NULL, NULL));
    printf("created-count %d\n", heif_context_number_of_sequence_tracks(c));
    heif_track_release(m);
    heif_track_release(v);
    heif_track_release(other);
    heif_context_free(foreign);
    heif_context_free(c);
}

// A visual track binds to one encoder instance, even when two instances
// advertise the same format. A fresh context isolates each rejected change.
static void encoder_changes(void) {
    for (int avif = 0; avif < 2; ++avif) {
        for (int change = 0; change < 4; ++change) {
            heif_context *c = heif_context_alloc();
            heif_track *t = NULL;
            heif_encoder *enc = NULL, *other = NULL;
            heif_compression_format codec = avif ? heif_compression_AV1 : heif_compression_HEVC;
            OK(heif_context_get_encoder_for_format(c, codec, &enc));
            if (change == 1)
                codec = avif ? heif_compression_HEVC : heif_compression_AV1;
            if (change < 2)
                OK(heif_context_get_encoder_for_format(c, codec, &other));
            heif_sequence_encoding_options *opts = heif_sequence_encoding_options_alloc();
            opts->gop_structure = heif_sequence_gop_structure_intra_only;
            opts->save_alpha_channel = 1;
            OK(heif_context_add_visual_sequence_track(c, 0, 0, heif_track_type_image_sequence, NULL, opts, &t));
            heif_image *one = picture(0, 0);
            OK(heif_track_encode_sequence_image(t, one, enc, opts));
            heif_image_release(one);
            uint16_t w, h;
            OK(heif_track_get_image_resolution(t, &w, &h));
            assert(w == 64 && h == 64);
            heif_image *two = sized_picture(change == 3, 1, change == 2 ? 96 : 64);
            heif_error e = heif_track_encode_sequence_image(t, two, other ? other : enc, opts);
            printf("change-%d-%d %d/%d\n", avif, change, e.code, e.subcode);
            assert((int)e.code == (change == 2 ? 2 : 5) && !e.subcode);
            heif_image_release(two);
            heif_sequence_encoding_options_release(opts);
            heif_track_release(t);
            heif_context_free(c);
            if (other)
                heif_encoder_release(other);
            heif_encoder_release(enc);
        }
    }
}
