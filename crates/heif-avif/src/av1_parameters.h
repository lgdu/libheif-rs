// SPDX-License-Identifier: LGPL-3.0-or-later
// Shared only by the optional rav1e and SVT bridges. See parameters.rs.
#include <stdint.h>

typedef struct {
    uint32_t rows, cols, min_q, max_q;
    int32_t qp; // -1 uses the quality mapping
    uint32_t tune, lossless;
} Av1Parameters;

static const Av1Parameters default_params = { 4, 4, 0, 63, -1, 1, 0 };
