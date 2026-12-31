// SPDX-License-Identifier: LGPL-3.0-or-later
// Two equally ranked encoders deliberately accept every integer. The host
// must check the metadata of the selected instance before calling either.
#include <libheif/heif.h>
#include <libheif/heif_plugin.h>
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#define OK(expr)                                                                                           \
    do {                                                                                                   \
        heif_error rc_ = (expr);                                                                           \
        if (rc_.code) {                                                                                    \
            fprintf(stderr, "%d %s %d/%d\n", __LINE__, #expr, rc_.code, rc_.subcode);                      \
            exit(1);                                                                                       \
        }                                                                                                  \
    } while (0)
enum { COUNT = 6 };
static const char *const keys[] = {"window", "level", "bucket", "weight", "tile", "mode"};
static const char *const names[] = {"p235-old", "p235-current"};
static const char *const options[][3] = {{"auto", "low", NULL}, {"auto", "high", NULL}};
static int points[][3] = {{-4, 0, 5}, {9, 10, 19}};
static heif_encoder_parameter records[2][COUNT];
static const heif_encoder_parameter *lists[2][COUNT + 1];
static int calls[2], live[2];
typedef struct {
    int id, value[COUNT];
    char mode[32];
} state;
static const char *old_name(void) { return names[0]; }
static const char *new_name(void) { return names[1]; }
static heif_error create(int id, void **out) {
    state *s = calloc(1, sizeof(*s));
    assert(s);
    s->id = id;
    for (int i = 0; i < 4; i++)
        s->value[i] = points[id][1];
    strcpy(s->mode, "auto");
    live[id]++;
    *out = s;
    return (heif_error){0};
}
static heif_error open0(void **p) { return create(0, p); }
static heif_error open1(void **p) { return create(1, p); }
static void release(void *p) {
    state *s = p;
    --live[s->id];
    free(p);
}
static int key(const char *name) {
    for (int i = 0; i < COUNT; i++)
        if (!strcmp(name, keys[i]))
            return i;
    abort();
}
static heif_error number(void *p, const char *k, int n) {
    state *s = p;
    calls[s->id]++;
    s->value[key(k)] = n;
    return (heif_error){0};
}
static heif_error get(void *p, const char *k, int *n) {
    *n = ((state *)p)->value[key(k)];
    return (heif_error){0};
}
static heif_error text(void *p, const char *k, const char *v) {
    state *s = p;
    assert(key(k) == 5 && strlen(v) < sizeof(s->mode));
    calls[s->id]++;
    strcpy(s->mode, v);
    return (heif_error){0};
}
static heif_error fetch(void *p, const char *k, char *v, int size) {
    assert(key(k) == 5 && size > 0);
    snprintf(v, (size_t)size, "%s", ((state *)p)->mode);
    return (heif_error){0};
}
static const heif_encoder_parameter **list(void *p) { return lists[((state *)p)->id]; }
static heif_encoder_plugin plugin[2];
static void prepare(int id, heif_compression_format fmt) {
    plugin[id] = (heif_encoder_plugin){.plugin_api_version = id ? 4 : 1,
                                       .compression_format = fmt,
                                       .id_name = names[id],
                                       .priority = 1100,
                                       .supports_lossy_compression = 1,
                                       .get_plugin_name = id ? new_name : old_name,
                                       .new_encoder = id ? open1 : open0,
                                       .free_encoder = release,
                                       .list_parameters = list,
                                       .set_parameter_integer = number,
                                       .get_parameter_integer = get,
                                       .set_parameter_boolean = number,
                                       .get_parameter_boolean = get,
                                       .set_parameter_string = text,
                                       .get_parameter_string = fetch};
    for (int j = 0; j < COUNT; j++) {
        heif_encoder_parameter *r = &records[id][j];
        lists[id][j] = r;
        *r = (heif_encoder_parameter){.version = id + 1,
                                      .name = keys[j],
                                      .type = j < 4    ? heif_encoder_parameter_type_integer
                                              : j == 4 ? heif_encoder_parameter_type_boolean
                                                       : heif_encoder_parameter_type_string,
                                      .has_default = id && (j & 1)};
        if (j < 4) {
            r->integer.default_value = points[id][1];
            if (j == 0 || j == 2) {
                r->integer.have_minimum_maximum = 1;
                r->integer.minimum = points[id][0];
                r->integer.maximum = points[id][2];
            }
            if (j == 1 || j == 2) {
                r->integer.num_valid_values = 3;
                r->integer.valid_values = points[id];
            }
        } else if (j == 5) {
            r->string.default_value = "auto";
            r->string.valid_values = options[id];
        }
    }
}
static void exercise(heif_encoder *encoder, int id, int k, int order, int fmt) {
    const char *name = keys[k];
    const heif_encoder_parameter *p = heif_encoder_list_parameters(encoder)[k];
    assert(p && !strcmp(heif_encoder_parameter_get_name(p), name));
    assert(heif_encoder_parameter_get_type(p) == records[id][k].type);
    int have = heif_encoder_has_default(encoder, name);
    int a = -1, b = -1, lo = -91, hi = -92, n = -1;
    const int *values = NULL;
    if (k < 4) {
        OK(heif_encoder_parameter_get_valid_integer_values(p, &a, &b, &lo, &hi, &n, &values));
        int left = -1, right = -1, start = -91, end = -92, count = -1;
        const int *second = NULL;
        OK(heif_encoder_parameter_integer_valid_values(encoder, name, &left, &right, &start, &end, &count,
                                                       &second));
        assert(left == a && right == b && a == b && lo == start && hi == end && count == n &&
               values == second);
        assert(n == 0 || (n == 3 && values && !memcmp(points[id], values, sizeof(points[id]))));
    }
    if (k == 5) {
        const char *const *s = NULL, *const *t = NULL;
        OK(heif_encoder_parameter_get_valid_string_values(p, &s));
        OK(heif_encoder_parameter_string_valid_values(encoder, name, &t));
        assert(s == t && s && !s[2] && !strcmp(s[1], options[id][1]));
    }
    int low = points[id][0], high = points[id][2];
    int tests[] = {low - 1, low, low + 1, points[id][1], high - 1, high, high + 1};
    const char *strings[] = {"auto", "low", "high", "foreign"};
    for (int generic = 0; generic <= 1; generic++) {
        for (int i = 0; i < (k == 5 ? 4 : k == 4 ? 3 : 7); i++) {
            char arg[32], out[64] = {0};
            int v = k == 4 ? i : tests[i];
            if (k == 5)
                strcpy(arg, strings[i]);
            else
                snprintf(arg, sizeof(arg), "%d", v);
            int before = calls[id], other = calls[1 - id];
            heif_error rc = generic  ? heif_encoder_set_parameter(encoder, name, arg)
                            : k == 5 ? heif_encoder_set_parameter_string(encoder, name, arg)
                            : k == 4 ? heif_encoder_set_parameter_boolean(encoder, name, v)
                                     : heif_encoder_set_parameter_integer(encoder, name, v);
            assert(other == calls[1 - id]);
            OK(heif_encoder_get_parameter(encoder, name, out, sizeof(out)));
            printf("%d,%d,%d,%s,%d,%d,%d,%d,%d,%d,%s,%d/%d,%s,%d\n", fmt, order,
                   plugin[id].plugin_api_version, name, have, a, lo, hi, n, generic, arg, rc.code,
                   rc.subcode, out, calls[id] - before);
        }
    }
}
int main(int argc, char **argv) {
    assert(argc == 3);
    int fmt = atoi(argv[1]), order = atoi(argv[2]);
    OK(heif_init(NULL));
    heif_context *ctx = heif_context_alloc();
    for (int j = 0; j < 2; j++) {
        int id = order ^ j;
        prepare(id, (heif_compression_format)fmt);
        OK(heif_register_encoder_plugin(&plugin[id]));
    }
    const heif_encoder_descriptor *all[2];
    assert(heif_get_encoder_descriptors((heif_compression_format)fmt, NULL, all, 2) == 2);
    heif_encoder *enc[2] = {0};
    for (int i = 0; i < 2; i++) {
        const heif_encoder_descriptor *desc = NULL;
        assert(heif_get_encoder_descriptors((heif_compression_format)fmt, names[i], &desc, 1) == 1);
        assert(desc == all[order ^ i] && !strcmp(heif_encoder_descriptor_get_id_name(desc), names[i]));
        OK(heif_context_get_encoder(ctx, desc, &enc[i]));
    }
    heif_context_free(ctx);
    for (int k = 0; k < COUNT; k++)
        for (int i = 0; i < 2; i++)
            exercise(enc[i], i, k, order, fmt);
    for (int i = 0; i < 2; i++)
        heif_encoder_release(enc[i]);
    assert(!live[0] && !live[1]);
    heif_deinit();
    return 0;
}
