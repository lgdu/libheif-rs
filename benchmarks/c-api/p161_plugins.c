// SPDX-License-Identifier: LGPL-3.0-or-later
// A module whose shared dependency is absent, then supplied, in one process.
#include <assert.h>
#include <dlfcn.h>
#include <stdio.h>
#include <libheif/heif.h>
#include <libheif/heif_plugin.h>

static void fallback(void) {
    heif_context *ctx = heif_context_alloc();
    heif_encoder *encoder = NULL;
    assert(ctx);
    assert(!heif_context_get_encoder_for_format(ctx, heif_compression_AV1, &encoder).code);
    assert(encoder && !heif_encoder_set_lossy_quality(encoder, 82).code);
    heif_encoder_release(encoder);
    heif_context_free(ctx);
}

int main(int argc, char **argv) {
    assert(argc == 4 || argc == 5);
    assert(!heif_init(NULL).code);
    const heif_plugin_info *plugin = NULL;
    heif_error rc = heif_load_plugin(argv[1], &plugin);
    assert(rc.code && !plugin);
    printf("missing_dependency,%d,%d\n", rc.code, rc.subcode);
    assert(!heif_get_encoder_descriptors(4, "fixture", NULL, 0));
    fallback();
    assert(!rename(argv[2], argv[3]));
    for (int i = 0; i < 3; ++i) {
        // As in plugins.c, the upstream registry needs an application
        // reference until unregister returns. Test Rust alone without it too.
        void *anchor = argc == 5 ? dlopen(argv[1], RTLD_NOW) : NULL;
        assert(argc == 4 || anchor);
        plugin = NULL;
        assert(!heif_load_plugin(argv[1], &plugin).code && plugin);
        const heif_encoder_descriptor *d;
        assert(heif_get_encoder_descriptors(4, "fixture", &d, 1) == 1);
        heif_context *ctx = heif_context_alloc();
        heif_encoder *encoder = NULL;
        assert(!heif_context_get_encoder(ctx, d, &encoder).code && encoder);
        assert(!heif_encoder_set_lossy_quality(encoder, 71).code);
        heif_encoder_release(encoder);
        heif_context_free(ctx);
        assert(!heif_unload_plugin(plugin).code);
        assert(!heif_get_encoder_descriptors(4, "fixture", NULL, 0));
        if (anchor) assert(!dlclose(anchor));
        fallback();
    }
    puts("reloads,3,3");
    heif_deinit();
    return 0;
}
