// SPDX-License-Identifier: LGPL-3.0-or-later
// A single process installs two known module builds under the same name.
// The modules use no shared codec state, so cleanup can be observed even
// when the reference implementation ends it before a retained session.
#define _GNU_SOURCE
#include <assert.h>
#include <libheif/heif.h>
#include <libheif/heif_plugin.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#ifdef _WIN32
#include <windows.h>
#define EXPORT __declspec(dllexport)
// An unattended Windows runner cannot dismiss CRT assertion dialogs.
#undef assert
#define assert(value)                                                                                      \
    do {                                                                                                   \
        if (!(value)) {                                                                                    \
            fprintf(stderr, "plugin assertion %s:%d: %s\n", __FILE__, __LINE__, #value);                   \
            fflush(stderr);                                                                                \
            _Exit(2);                                                                                      \
        }                                                                                                  \
    } while (0)
#else
#include <dlfcn.h>
#define EXPORT
#endif

static const char id[] = "p235-epoch";
struct events {
    unsigned init, stop, created, destroyed, reads;
    size_t n;
    char path[96];
};
#ifdef BUILD
#if defined(_WIN32)
static struct events *logbook;
#else
extern struct events observations;
static struct events *const logbook = &observations;
#endif

static void note(char c) {
    size_t n = logbook->n;
    assert(n + 2 < sizeof(logbook->path));
    logbook->path[n] = (char)('0' + BUILD);
    logbook->path[n + 1] = c;
    logbook->n += 2;
}
static void start(void) {
#ifdef _WIN32
    logbook = (struct events *)(void *)GetProcAddress(GetModuleHandleW(NULL), "observations");
    assert(logbook);
#endif
    logbook->init++;
    note('I');
}
static void stop(void) {
    logbook->stop++;
    note('C');
}
static const char *name(void) { return BUILD == 1 ? "epoch one" : "epoch two"; }
static heif_error open_encoder(void **out) {
    int *v = malloc(sizeof(*v));
    assert(v);
    *v = BUILD;
    *out = v;
    logbook->created++;
    note('N');
    return (heif_error){0};
}
static void close_encoder(void *out) {
    assert(*(int *)out == BUILD);
    free(out);
    logbook->destroyed++;
    note('F');
}
static heif_error get(void *out, const char *key, int *v) {
    assert(!strcmp(key, "epoch"));
    *v = *(int *)out;
    logbook->reads++;
    note('R');
    return (heif_error){0};
}
static heif_encoder_plugin table = {.plugin_api_version = 4,
                                    .compression_format = heif_compression_AV1,
                                    .id_name = id,
                                    .priority = 1500,
                                    .supports_lossy_compression = 1,
                                    .get_plugin_name = name,
                                    .init_plugin = start,
                                    .cleanup_plugin = stop,
                                    .new_encoder = open_encoder,
                                    .free_encoder = close_encoder,
                                    .get_parameter_integer = get,
                                    .minimum_required_libheif_version =
                                        BUILD == 1 ? 0x01150000 : 0x01170000};
EXPORT heif_plugin_info plugin_info = {1, heif_plugin_type_encoder, &table, NULL};
#else

EXPORT struct events observations;
static const char *filename;
static int discovery, reference, round_no, mode, epoch, method;
static heif_encoder *kept;
static void *anchor;
static void ok(heif_error e) {
    if (e.code) {
        fprintf(stderr, "round %d %d/%d %s\n", round_no, e.code, e.subcode, e.message);
        exit(2);
    }
}

static int loaded(void) {
#ifdef _WIN32
    return GetModuleHandleW(L"p235-live.dll") != NULL;
#else
    void *p = dlopen(filename, RTLD_NOW | RTLD_NOLOAD);
    if (p)
        dlclose(p);
    return p != NULL;
#endif
}
static void install(const char *next) {
    assert(!loaded());
#ifdef _WIN32
    assert(MoveFileExA(next, filename, MOVEFILE_REPLACE_EXISTING));
#else
    assert(!rename(next, filename));
#endif
    // Keep an independent native handle for the reference. Its unload
    // path can release the OS handle before invoking cleanup. The Rust
    // sessions must keep their own module live without this aid.
    if (reference) {
#ifdef _WIN32
        anchor = LoadLibraryA(filename);
#else
        anchor = dlopen(filename, RTLD_NOW);
#endif
        assert(anchor);
    }
}
static const heif_encoder_descriptor *describe(void) {
    const heif_encoder_descriptor *d = NULL;
    int total = heif_get_encoder_descriptors(heif_compression_AV1, id, NULL, 0);
    if (!total)
        return NULL;
    assert(total == 1 && heif_get_encoder_descriptors(heif_compression_AV1, id, &d, 1) == 1);
    assert(!strcmp(heif_encoder_descriptor_get_name(d), epoch == 1 ? "epoch one" : "epoch two"));
    return d;
}
static void verify(heif_encoder *e) {
    int value = 0;
    ok(heif_encoder_get_parameter_integer(e, "epoch", &value));
    assert(value == epoch);
}
static void *retire(void *p) {
    if (!reference)
        verify(p);
    heif_encoder_release(p);
    return NULL;
}
static void finish(void) {
    if (mode >= 2)
        heif_deinit();
    unsigned early = observations.stop;
    int mapped = loaded();
    if (kept) {
#ifdef _WIN32
        // UCRT may already be draining thread-local state in atexit.
        // Retire on this thread at process exit. Modes 1 and 2 still
        // exercise cross-thread retirement after unload and deinit.
        if (mode == 3) {
            retire(kept);
        } else
#endif
        {
            pthread_t worker;
            assert(!pthread_create(&worker, NULL, retire, kept));
            assert(!pthread_join(worker, NULL));
        }
        kept = NULL;
    }
    if (mode < 2 && method != 2)
        heif_deinit();
    if (reference) {
#ifdef _WIN32
        assert(FreeLibrary(anchor));
#else
        assert(!dlclose(anchor));
#endif
        anchor = NULL;
    }
    int remains = loaded();
    struct events ev = observations;
    assert(ev.created == ev.destroyed && ev.init > 0 && ev.stop > 0);
    if (method != 3 || !reference)
        assert(!remains);
    if (!reference) {
        assert(early == (mode == 0) && mapped == (mode != 0));
        assert(ev.init == 1 && ev.stop == 1);
    }
    printf("%s,%d,%d,%d,%d,%d,%d,%d,%u,%u,%u,%u,%u,%u,%d,%s\n", reference ? "upstream" : "rust", discovery,
           method, round_no, mode, epoch, reference, mapped, early, ev.init, ev.stop, ev.created,
           ev.destroyed, ev.reads, remains, ev.path);
    fflush(stdout);
}
static heif_encoder *session(heif_context *ctx) {
    const heif_encoder_descriptor *d = describe();
    assert(d);
    heif_encoder *e = NULL;
    ok(heif_context_get_encoder(ctx, d, &e));
    verify(e);
    return e;
}

int main(int argc, char **argv) {
    assert(argc == 16);
    discovery = atoi(argv[1]);
    reference = atoi(argv[2]);
    filename = argv[4];
    const char *directory = argv[3];
    method = atoi(argv[14]);
    int start = atoi(argv[15]);
    int end = method == 3 ? (reference ? start + 1 : 9) : 2;
    for (round_no = start; round_no < end; round_no++) {
        epoch = 1 + round_no % 2;
        mode = method != 3 ? 0 : round_no == 8 ? 3 : round_no % 3;
        observations = (struct events){0};
        install(argv[5 + round_no]);
        ok(heif_init(NULL));
        assert((describe() != NULL) == (discovery && method >= 2));
        const heif_plugin_info *p = NULL, *list[2] = {0};
        int n = 0;
        if (method == 0 || method == 3)
            ok(heif_load_plugin(filename, &p));
        if (method == 1 || method == 3) {
            ok(heif_load_plugins(directory, list, &n, 2));
            assert(n == 1 && list[0] && !list[1]);
            if (method == 3)
                assert(list[0] == p);
            p = list[0];
        }
        heif_context *ctx = heif_context_alloc();
        heif_encoder *a = session(ctx);
        if (method == 3)
            ok(heif_unload_plugin(p));
        kept = session(ctx);
        heif_encoder_release(a);
        if (mode == 0) {
            heif_encoder_release(kept);
            kept = NULL;
        }
        if (method == 2) {
            heif_context_free(ctx);
            ok(heif_init(NULL));
            heif_deinit();
            heif_deinit();
            finish();
            continue;
        }
        if (mode < 2) {
            if (discovery && method == 3) {
                ok(heif_unload_plugin(p));
                assert(describe());
            }
            ok(heif_unload_plugin(p));
            assert(!describe());
            if (mode == 1) {
                ok(heif_load_plugin(filename, &p));
                heif_encoder *again = session(ctx);
                heif_encoder_release(again);
                ok(heif_unload_plugin(p));
                assert(!describe());
            }
        }
        heif_context_free(ctx);
        if (mode == 3) {
            // A native application can still hold its last session at exit.
            assert(!atexit(finish));
            return 0;
        }
        finish();
    }
    return 0;
}
#endif
