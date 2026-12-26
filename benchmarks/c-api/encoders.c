// SPDX-License-Identifier: LGPL-3.0-or-later
// Build once against upstream headers. Compare stdout from the two DSOs.
// stderr reports the complete inventory (including plugins outside P12.5).
#define _GNU_SOURCE
#include <assert.h>
#include <dlfcn.h>
#include <libheif/heif.h>
#include <libheif/heif_plugin.h>
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>

static void status(const char *name, heif_error err) {
    printf("%s,%d/%d\n", name, err.code, err.subcode);
}

// The two encoders use continuous ranges. Check the discrete-list branch
// separately with a public heif_plugin.h descriptor, without registration.
static void discrete(void) {
    int entries[] = {2, 4, 8};
    heif_encoder_parameter p = {
        .version = 2, .name = "test", .type = heif_encoder_parameter_type_integer,
        .integer = {.valid_values = entries, .num_valid_values = 3}
    };
    int a = 1, b = 1, min = -1, max = -1, n = 0;
    const int *values = NULL;
    assert(!heif_encoder_parameter_get_valid_integer_values(&p, &a, &b, &min, &max, &n, &values).code);
    assert(!a && !b && min == -1 && max == -1 && n == 3 && values == entries);
    assert(!heif_encoder_parameter_get_valid_integer_range(&p, NULL, NULL, NULL).code);
}

static void current(heif_encoder *e, const char *name) {
    char value[40] = {0}, small[3] = {'?', '?', '!'};
    int i = -1, b = -1;
    heif_error get = heif_encoder_get_parameter(e, name, value, sizeof value);
    heif_error integer = heif_encoder_get_parameter_integer(e, name, &i);
    heif_error boolean = heif_encoder_get_parameter_boolean(e, name, &b);
    heif_error truncated = heif_encoder_get_parameter(e, name, small, 2);
    assert(small[2] == '!' && (truncated.code || !small[1]));
    assert(get.code == truncated.code && get.subcode == truncated.subcode);
    printf("get,%s,%d/%d,%s,%d/%d,%d,%d/%d,%d,%d\n", name, get.code, get.subcode,
           value, integer.code, integer.subcode, i, boolean.code, boolean.subcode, b, small[0]);
}

static void inspect(heif_encoder *e, const heif_encoder_parameter *p) {
    const char *name = heif_encoder_parameter_get_name(p);
    assert(!strcmp(name, p->name) && heif_encoder_parameter_get_type(p) == p->type);
    assert(heif_encoder_has_default(e, name) == p->has_default);
    printf("parameter,%s,%d,%d,%d,", name, p->version, p->type, p->has_default);
    if (p->type == heif_encoder_parameter_type_integer) {
        int a, b, min, max, n;
        const int *values = &n;
        assert(!heif_encoder_parameter_get_valid_integer_values(p, &a, &b, &min, &max, &n, &values).code);
        assert(a && b && !n && values == &n && p->integer.have_minimum_maximum);
        assert(!p->integer.num_valid_values && min == p->integer.minimum && max == p->integer.maximum);
        printf("%d,%d,%d\n", p->integer.default_value, min, max);
        a = b = 0;
        min = max = n = -1;
        assert(!heif_encoder_parameter_integer_valid_values(e, name, &a, &b, &min, &max, &n, &values).code);
        assert(a && b && !n && min == p->integer.minimum && max == p->integer.maximum);
        assert(!heif_encoder_parameter_get_valid_integer_range(p, &a, &min, NULL).code);
        assert(!heif_encoder_parameter_integer_valid_range(e, name, &b, NULL, &max).code);
        assert(a && b && min == p->integer.minimum && max == p->integer.maximum);
    } else if (p->type == heif_encoder_parameter_type_boolean) {
        printf("%d\n", p->boolean.default_value);
    } else {
        const char *const *choices = NULL, *const *named = NULL;
        assert(!heif_encoder_parameter_get_valid_string_values(p, &choices).code);
        assert(!heif_encoder_parameter_string_valid_values(e, name, &named).code);
        assert(choices && named && p->string.valid_values);
        printf("%s", p->string.default_value);
        int i = 0;
        for (; choices[i]; ++i) {
            assert(!strcmp(named[i], choices[i]) && !strcmp(p->string.valid_values[i], choices[i]));
            printf(",%s", choices[i]);
        }
        assert(!named[i] && !p->string.valid_values[i]);
        putchar('\n');
    }
    current(e, name);
}

static void change(heif_encoder *e, const heif_encoder_parameter *p) {
    const char *name = p->name;
    printf("change,%s\n", name);
    if (p->type == heif_encoder_parameter_type_integer) {
        int min = p->integer.minimum, max = p->integer.maximum;
        const int values[] = {min, min - 1, max, max + 1};
        for (int i = 0; i < 4; ++i) {
            status("typed", heif_encoder_set_parameter_integer(e, name, values[i]));
            current(e, name);
        }
        status("generic", heif_encoder_set_parameter(e, name, " +03xyz"));
    } else if (p->type == heif_encoder_parameter_type_boolean) {
        status("typed", heif_encoder_set_parameter_boolean(e, name, -1));
        current(e, name);
        status("generic", heif_encoder_set_parameter(e, name, "TRUE"));
        current(e, name);
        status("generic", heif_encoder_set_parameter(e, name, "true"));
    } else {
        for (const char *const *s = p->string.valid_values; *s; ++s) {
            status(*s, heif_encoder_set_parameter_string(e, name, *s));
            char value[24];
            memset(value, '?', sizeof value);
            assert(!heif_encoder_get_parameter_string(e, name, value, sizeof value).code);
            assert(!value[sizeof value - 1]);
            printf("string,%s,%s\n", name, value);
        }
        status("generic", heif_encoder_set_parameter(e, name, "unknown"));
    }
    current(e, name);
}

static void probe(heif_compression_format format, const char *id) {
    const heif_encoder_descriptor *d[2] = {0}, *legacy = NULL;
    assert(heif_have_encoder_for_format(format));
    assert(heif_get_encoder_descriptors(format, NULL, NULL, 0) == 1);
    assert(!heif_get_encoder_descriptors(format, id, d, 0) && !d[0]);
    assert(heif_get_encoder_descriptors(0, id, d, 1) == 1 && !d[1]);
    assert(heif_context_get_encoder_descriptors(NULL, format, id, &legacy, 1) == 1);
    assert(!strcmp(id, heif_encoder_descriptor_get_id_name(d[0])));
    assert(heif_encoder_descriptor_get_compression_format(legacy) == format);
    assert(!heif_get_encoder_descriptors(format, "unknown", NULL, 0));
    printf("encoder,%s,%s,%d,%d,%d,%d\n", id, heif_encoder_descriptor_get_name(d[0]),
           heif_encoder_descriptor_supports_lossy_compression(d[0]),
           heif_encoder_descriptor_supports_lossless_compression(d[0]),
           heif_encoder_descriptor_supportes_lossy_compression(legacy),
           heif_encoder_descriptor_supportes_lossless_compression(legacy));
    heif_encoder *e = NULL, *other = NULL;
    assert(!heif_context_get_encoder(NULL, d[0], &e).code && e);
    assert(!heif_context_get_encoder_for_format(NULL, format, &other).code && other && other != e);
    assert(!strcmp(heif_encoder_get_name(other), heif_encoder_get_name(e)));
    assert(!strcmp(heif_encoder_get_name(e), heif_encoder_descriptor_get_name(d[0])));

    const heif_encoder_parameter *const *list = heif_encoder_list_parameters(e);
    for (int i = 0; list[i]; ++i) inspect(e, list[i]);
    for (int i = 0; list[i]; ++i) change(e, list[i]);
    status("wrong-type", heif_encoder_set_parameter_integer(e, "lossless", 1));
    status("wrong-type", heif_encoder_set_parameter_boolean(e, "quality", 1));
    status("wrong-type", heif_encoder_set_parameter_string(e, "quality", "100"));
    status("wrong-type", heif_encoder_parameter_integer_valid_range(e, "lossless", NULL, NULL, NULL));
    status("wrong-type", heif_encoder_parameter_string_valid_values(e, "quality", NULL));
    status("unknown", heif_encoder_set_parameter(e, "unknown", "value"));
    assert(!heif_encoder_has_default(e, "unknown"));
    current(e, "unknown");
    status("custom", heif_encoder_set_parameter(e, "x265:frame-threads", "1"));
    status("custom", heif_encoder_set_parameter(e, "aom:end-usage", "cq"));
    const int levels[] = {-1, 0, 4, 5};
    for (int i = 0; i < 4; ++i) status("logging", heif_encoder_set_logging_level(e, levels[i]));
    heif_encoder_release(e);

    current(other, "quality");
    status("quality", heif_encoder_set_lossy_quality(other, 81));
    status("quality", heif_encoder_set_lossy_quality(other, -1));
    status("quality", heif_encoder_set_lossy_quality(other, 101));
    current(other, "quality");
    if (format == heif_compression_AV1) current(other, "alpha-quality");
    status("lossless", heif_encoder_set_lossless(other, 1));
    current(other, "lossless");
    status("lossless", heif_encoder_set_lossless(other, 0));
    if (format == heif_compression_AV1) {
        current(other, "max-q");
        current(other, "alpha-max-q");
        current(other, "lossless-alpha");
    }
    heif_encoder_release(other);
}

int main(int argc, char **argv) {
    Dl_info info;
    struct stat want, got;
    assert(argc == 2 && dladdr((void *)heif_get_encoder_descriptors, &info));
    assert(!stat(argv[1], &want) && !stat(info.dli_fname, &got));
    assert(want.st_dev == got.st_dev && want.st_ino == got.st_ino);
    assert(!heif_init(NULL).code);
    discrete();
    const heif_encoder_descriptor *all[32];
    int count = heif_get_encoder_descriptors(0, NULL, all, 32);
    assert(count >= 2 && heif_get_encoder_descriptors(0, NULL, NULL, 0) == count);
    fprintf(stderr, "encoders (%d)", count);
    for (int i = 0; i < count; ++i) fprintf(stderr, " %s", heif_encoder_descriptor_get_id_name(all[i]));
    fputc('\n', stderr);
    heif_encoder *e = NULL;
    status("unsupported", heif_context_get_encoder_for_format(NULL, 999, &e));
    assert(!e && !heif_have_encoder_for_format(999));
    status("null", heif_context_get_encoder(NULL, NULL, &e));
    status("null", heif_context_get_encoder_for_format(NULL, heif_compression_HEVC, NULL));
    status("null", heif_encoder_set_lossy_quality(NULL, 42));
    status("null", heif_encoder_set_logging_level(NULL, 3));
    status("null", heif_encoder_set_lossless(NULL, 1));
    probe(heif_compression_HEVC, "x265");
    probe(heif_compression_AV1, "aom");
    heif_encoder_release(NULL);
    heif_deinit();
    return 0;
}
