// SPDX-License-Identifier: LGPL-3.0-or-later
#pragma once
// Check the actual provider of a client's imported function, not a
// separately opened probe library. Function addresses are not call counts.
#include <assert.h>
#ifdef _WIN32
#ifndef NOMINMAX
#define NOMINMAX
#endif
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <stdlib.h>
#include <string.h>
static inline void check_provider(const void *address, const char *path) {
    HMODULE module = NULL;
    char loaded[MAX_PATH], expected[MAX_PATH];
    assert(GetModuleHandleExA(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS |
                              GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                              (LPCSTR)address, &module));
    DWORD n = GetModuleFileNameA(module, loaded, sizeof loaded);
    assert(n > 0 && n < sizeof loaded && _fullpath(expected, path, sizeof expected));
    assert(!_stricmp(loaded, expected));
}
#else
#include <dlfcn.h>
#include <sys/stat.h>
static inline void check_provider(const void *address, const char *path) {
    Dl_info info;
    struct stat a, b;
    assert(dladdr(address, &info) && info.dli_fname);
    assert(!stat(info.dli_fname, &a) && !stat(path, &b));
    assert(a.st_dev == b.st_dev && a.st_ino == b.st_ino);
}
#endif
