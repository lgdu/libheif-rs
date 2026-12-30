// SPDX-License-Identifier: LGPL-3.0-or-later
// Test-only entry points shared with the UIKit host.
#pragma once

#ifdef __cplusplus
extern "C" {
#endif
int heif_probe_cancel(const char *path);
int heif_probe_cpp(const char *path);
#ifdef __cplusplus
}
#endif
