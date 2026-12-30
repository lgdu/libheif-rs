// SPDX-License-Identifier: LGPL-3.0-or-later
// Two decoder workers share the options table until the callback returns.
#include <pthread.h>
enum { workers = 2, per_worker = 2048 };
typedef struct {
    const heif_security_limits *table;
    heif_image *live[per_worker];
} pool_slot;
static pool_slot slots[workers];
static int with_pool;

static void *allocate_pool(void *opaque) {
    pool_slot *slot = opaque;
    for (unsigned i = 0; i < per_worker; ++i) {
        assert(!slot->live[i]);
        OK(canvas(&slot->live[i], slot->table));
        size_t stride;
        uint8_t *p = heif_image_get_plane2(slot->live[i], heif_channel_Y, &stride);
        assert(p && stride >= 64);
        for (int y = 0; y < 64; ++y)
            memset(p + y * stride, 73, 64);
    }
    return NULL;
}

static void *release_pool(void *opaque) {
    pool_slot *slot = opaque;
    for (unsigned i = 0; i < per_worker; ++i) {
        size_t stride;
        const uint8_t *p = heif_image_get_plane_readonly2(slot->live[i], heif_channel_Y, &stride);
        assert(p && stride >= 64 && p[63 * stride + 63] == 73);
        heif_image_release(slot->live[i]);
        slot->live[i] = NULL;
    }
    slot->table = NULL;
    return NULL;
}

static void pool(const heif_security_limits *table, int release) {
    pthread_t threads[workers];
    for (int i = 0; i < workers; ++i) {
        pool_slot *slot = slots + i;
        slot->table = table;
        assert(!pthread_create(&threads[i], NULL, release ? release_pool : allocate_pool, slot));
    }
    for (int i = 0; i < workers; ++i)
        assert(!pthread_join(threads[i], NULL));
}

// /proc reports this process after exec, excluding the Python launcher's RSS.
static unsigned high_water_kib(void) {
    FILE *f = fopen("/proc/self/status", "r");
    assert(f);
    char line[256];
    unsigned kib = 0;
    while (fgets(line, sizeof line, f))
        if (sscanf(line, "VmHWM: %u kB", &kib) == 1)
            break;
    fclose(f);
    assert(kib);
    return kib;
}
