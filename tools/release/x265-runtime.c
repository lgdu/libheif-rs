// SPDX-License-Identifier: LGPL-3.0-or-later
// Linux shared SDK only. GNU ld wraps the bridge's single versioned x265
// entry point. The static archive keeps its normal direct x265 reference.
#define _POSIX_C_SOURCE 200809L
#include <dlfcn.h>
#include <pthread.h>
#include <stdint.h>
#include <x265.h>

#define JOIN_IMPL(a,b) a##b
#define JOIN(a,b) JOIN_IMPL(a,b)
#define STR_IMPL(x) #x
#define STR(x) STR_IMPL(x)

static pthread_once_t once = PTHREAD_ONCE_INIT;
static void *library;
static const x265_api *(*get_api)(int);

static void resolve_encoder(void) {
    // Match the header's exact ABI and the normal ELF loader search path.
    // Never fall back to an unversioned library or a different build.
    void *handle = dlopen("libx265.so." STR(X265_BUILD), RTLD_NOW | RTLD_LOCAL);
    if (!handle) return;
    get_api = dlsym(handle, STR(x265_api_get));
    if (!get_api) {
        dlclose(handle);
        return;
    }
    library = handle;
}

const x265_api *JOIN(__wrap_, x265_api_get)(int depth) {
    if (pthread_once(&once, resolve_encoder) || !get_api) return NULL;
    return get_api(depth);
}

// Tables and version strings belong to x265. They remain valid for the
// entire lifetime of the provider, including outstanding encoder sessions.
__attribute__((destructor)) static void release_encoder(void) {
    if (library) dlclose(library);
}
