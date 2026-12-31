// SPDX-License-Identifier: LGPL-3.0-or-later
// Track the exact read and push order. A blocked read is released by a
// different thread. No time-based guess is used to establish the barrier.
#include <pthread.h>
#include <time.h>

typedef struct {
    size_t start, size;
    unsigned dt;
} packet_range;
static packet_range packets[2][frames];
static uint8_t file_bytes[1 << 18];
static size_t file_size;
static char events[2048], transfers[2048];
static unsigned used, reads, first_read, partial;
static pthread_mutex_t gate = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t changed = PTHREAD_COND_INITIALIZER;
static int parked, released, returned, blocked_lane, blocked_packet, io_failure, stopped;
static void trace_event(int lane, int what) {
    assert(lane >= 0 && lane <= 1 && what >= 0 && what <= 9 && used + 2 < sizeof(events));
    events[used++] = lane ? 'A' : 'C';
    events[used++] = (char)('0' + what);
    events[used] = 0;
}

static void trace_input(int lane, const uint8_t *data, size_t n, uintptr_t user) {
    packet_range p = packets[lane][user];
    assert(n >= p.size && !memcmp(data + n - p.size, file_bytes + p.start, p.size));
    trace_event(lane, (int)user);
}

static int64_t movie_tell(void *arg) { return (int64_t)*(size_t *)arg; }
static int movie_seek(int64_t p, void *arg) {
    if (p < 0 || (uint64_t)p > file_size)
        return 1;
    *(size_t *)arg = (size_t)p;
    return 0;
}
static heif_reader_grow_status movie_wait(int64_t p, void *arg) {
    (void)arg;
    return p >= 0 && (uint64_t)p <= file_size ? heif_reader_grow_status_size_reached
                                              : heif_reader_grow_status_size_beyond_eof;
}
static heif_reader_range_request_result movie_request(uint64_t start, uint64_t end, void *arg) {
    assert(start <= end);
    return (heif_reader_range_request_result){.status = movie_wait((int64_t)end, arg),
                                              .range_end = end > file_size ? file_size : end};
}
static int movie_read(void *dst, size_t n, void *arg) {
    size_t *pos = arg;
    if (n > file_size - *pos)
        return 1;
    for (int lane = 0; lane < 2; lane++)
        for (int k = 0; k < frames; k++) {
            packet_range p = packets[lane][k];
            if (*pos + n <= p.start || *pos >= p.start + p.size)
                continue;
            if (*pos != p.start || n != p.size) {
                partial++;
                continue;
            }
            assert(reads * 2 + 2 < sizeof(transfers));
            transfers[reads * 2] = lane ? 'A' : 'C';
            transfers[reads * 2 + 1] = (char)('0' + k);
            ++reads;
            transfers[reads * 2] = 0;
            if (blocked_lane == lane && blocked_packet == k && !stopped) {
                assert(!pthread_mutex_lock(&gate));
                parked = 1;
                assert(!pthread_cond_broadcast(&changed));
                while (!released)
                    assert(!pthread_cond_wait(&changed, &gate));
                assert(!pthread_mutex_unlock(&gate));
                trace_event(lane, 9);
                stopped = 1;
                if (io_failure)
                    return 1;
            }
        }
    memcpy(dst, file_bytes + *pos, n);
    *pos += n;
    return 0;
}
typedef struct {
    heif_track *t;
    heif_error err;
    heif_image *out;
    heif_raw_sequence_sample *raw;
    int packet;
} attempt;
static void *read_one(void *arg) {
    attempt *a = arg;
    a->err = a->packet ? heif_track_get_next_raw_sequence_sample(a->t, &a->raw) : read_next(a->t, &a->out);
    assert(!pthread_mutex_lock(&gate));
    returned = 1;
    assert(!pthread_cond_broadcast(&changed));
    assert(!pthread_mutex_unlock(&gate));
    return NULL;
}

static void try_park(attempt *a) {
    pthread_t worker;
    parked = released = returned = 0;
    assert(!pthread_create(&worker, NULL, read_one, a));
    assert(!pthread_mutex_lock(&gate));
    struct timespec limit;
    assert(!clock_gettime(CLOCK_REALTIME, &limit));
    limit.tv_sec += 10;
    while (!parked && !returned)
        assert(!pthread_cond_timedwait(&changed, &gate, &limit));
    if (parked)
        assert(!returned && !stopped);
    released = 1;
    assert(!pthread_cond_broadcast(&changed));
    assert(!pthread_mutex_unlock(&gate));
    assert(!pthread_join(worker, NULL));
}
static void callback_case(int version, int kind, int lane, int block, int stop) {
    size_t pos = 0;
    movie = 1;
    scratch = 1;
    loose = failed = 0;
    fail_lane = -1;
    armed = kind == 0 ? 3u : 0u;
    watching = kind == 0;
    faults = used = reads = partial = 0;
    events[0] = transfers[0] = 0;
    int before = opened;
    blocked_lane = -1;
    stopped = 0;
    io_failure = stop;
    heif_reader reader = {.reader_api_version = version,
                          .get_position = movie_tell,
                          .seek = movie_seek,
                          .read = movie_read,
                          .wait_for_file_size = movie_wait,
                          .request_range = version == 2 ? movie_request : NULL};
    heif_context *ctx = heif_context_alloc();
    heif_security_limits *limits = heif_context_get_security_limits(ctx);
    limits->max_total_memory = 1 << 20;
    limits->max_sequence_frames = 19;
    OK(heif_context_read_from_reader(ctx, &reader, &pos, NULL));
    first_read = reads;
    heif_track *a = heif_context_get_track(ctx, 0), *b = heif_context_get_track(ctx, 0);
    assert(a && b && heif_track_has_alpha_channel(a));
    printf("%d,%d,%d,%d,%d,%d,%u,", api, version, kind, lane, block, stop, first_read);
    unsigned done = 0;
    for (unsigned call = 0; call < frames + 6; call++) {
        attempt act = {.t = call % 2 ? a : b, .packet = kind == 2};
        if (!stopped && (kind != 0 || faults)) {
            blocked_lane = lane;
            blocked_packet = block;
            try_park(&act);
        } else
            read_one(&act);
        if (call)
            printf(" ");
        printf("%d/%d", act.err.code, act.err.subcode);
        if (act.err.code) {
            assert(!act.raw && !act.out);
            if (act.err.code == heif_error_End_of_sequence ||
                act.err.code == heif_error_Decoder_plugin_error)
                break;
        } else if (kind == 2) {
            assert(act.raw && done < frames);
            size_t n;
            const uint8_t *data = heif_raw_sequence_sample_get_data(act.raw, &n);
            packet_range p = packets[0][done];
            assert(n == p.size && !memcmp(data, file_bytes + p.start, n));
            assert(heif_raw_sequence_sample_get_duration(act.raw) == p.dt);
            heif_raw_sequence_sample_release(act.raw);
            ++done;
        } else {
            assert(act.out && done < frames);
            printf("=%d.%d.%u", value(act.out, heif_channel_Y), value(act.out, heif_channel_Alpha),
                   heif_image_get_duration(act.out));
            heif_image_release(act.out);
            ++done;
        }
    }
    heif_track_release(a);
    heif_context_free(ctx);
    heif_track_release(b);
    assert(opened == closed);
    printf(",%u,%u,%u,%u,%u,%d,%s,%s\n", done, faults, stopped, reads, partial, opened - before, events,
           transfers);
    fflush(stdout);
}
static void callback_cases(int builtin) {
    FILE *file = fopen("movie.heics", "rb");
    assert(file);
    file_size = fread(file_bytes, 1, sizeof(file_bytes), file);
    assert(file_size && feof(file));
    fclose(file);
    file = fopen("layout", "r");
    assert(file);
    for (int j = 0; j < 2; j++)
        for (int i = 0; i < frames; i++) {
            packet_range *p = &packets[j][i];
            assert(fscanf(file, "%zu %zu %u", &p->start, &p->size, &p->dt) == 3);
            assert(p->size && p->start + p->size <= file_size);
        }
    fclose(file);
    for (int version = 1; version <= 2; version++) {
        for (int kind = builtin ? 1 : 0; kind <= (builtin ? 2 : 0); kind++) {
            for (int lane = 0; lane <= (kind == 2 ? 0 : 1); lane++)
                for (int i = 0; i < frames; i += 3)
                    for (int stop = 0; stop <= 1; stop++)
                        callback_case(version, kind, lane, i, stop);
        }
    }
}
