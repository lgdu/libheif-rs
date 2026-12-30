// SPDX-License-Identifier: LGPL-3.0-or-later
// A host may provide a licensed x265 build. Never load files or search paths.
// Use the versioned interface checked by the regular encoder bridge.
#ifndef HEIF_MOBILE_X265_LOOKUP_H
#define HEIF_MOBILE_X265_LOOKUP_H
#include "upstream/x265.h"
#include <dlfcn.h>
#define HEIF_STRING_(value) #value
#define HEIF_STRING(value) HEIF_STRING_(value)
static inline const x265_api *heif_mobile_get_api(int depth) {
    typedef const x265_api *(*get_api_fn)(int);
    get_api_fn get_api = (get_api_fn)dlsym(RTLD_DEFAULT, HEIF_STRING(x265_api_get));
    return get_api ? get_api(depth) : NULL;
}
#undef x265_api_get
#define x265_api_get heif_mobile_get_api
#endif
