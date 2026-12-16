// Same four disjoint ranges and checked i32 operations as partitions.jx.
// Compile with -DSTAGED=1 for private map outputs + parent writeback,
// or -DSTAGED=0 for in-place maps without rollback. -DREUSE=1 retains
// scratch space across batches for the same lifetime as the worker pool.
#include "threads.h"
#include <string.h>

// Optional hand-written comparison, not the compiler-default C baseline.
#if JX_AVX2
#include "partitions_avx2.h"
#endif

#ifndef STAGED
#error "select -DSTAGED=0 or -DSTAGED=1"
#endif
#ifndef REUSE
#define REUSE 0
#endif

#ifndef RANGE_SIZE
#define RANGE_SIZE 262144
#endif
enum { N = RANGE_SIZE, LANES = 4, BATCHES = 16 };
_Static_assert(N >= 2 && N <= 262144, "invalid partition size");
static pthread_barrier_t phase;
typedef struct {
    int32_t *input, *output;
    int delta; // zero selects inclusive scan
} Range;

static void rendezvous(void) {
    int rc = pthread_barrier_wait(&phase);
    if (rc != PTHREAD_BARRIER_SERIAL_THREAD) check(rc);
}

static void *worker(void *arg) {
    Range *r = arg;
    for (int batch = 0; batch < BATCHES; ++batch) {
        rendezvous();
#if JX_AVX2
        _Static_assert(N % 256 == 0, "AVX2 benchmark requires whole blocks");
        if (!transform_avx2(r->input, r->output, N / 256, r->delta)) exit(1);
#else
        int64_t sum = 0;
        for (int i = 0; i < N; ++i) {
            int64_t x = r->input[i];
            int64_t value = r->delta ? x + r->delta : (sum += x);
            if (value < INT32_MIN || value > INT32_MAX) exit(1);
            r->output[i] = (int32_t)value;
        }
#endif
        rendezvous();
    }
    return NULL;
}

int main(void) {
#if JX_AVX2
    if (!__builtin_cpu_supports("avx2")) {
        fputs("hand-written C benchmark requires AVX2\n", stderr);
        return 1;
    }
#endif
    int32_t *cells = calloc(LANES * N, sizeof *cells);
    if (!cells) return 1;
    pthread_t threads[LANES];
    Range jobs[LANES] = {0};
    check(pthread_barrier_init(&phase, NULL, LANES + 1));
    for (int i = 0; i < LANES; ++i) {
        cells[i * N] = 7 + i;
        cells[(i + 1) * N - 1] = 3 - i;
        check(pthread_create(&threads[i], NULL, worker, &jobs[i]));
    }
    for (int batch = 0; batch < BATCHES; ++batch) {
        int dst = (batch % 2) * 2 * N, src = 2 * N - dst;
        for (int i = 0; i < LANES; ++i) {
            Range *r = &jobs[i];
            r->input = cells + (i < 2 ? dst : src) + i % 2 * N;
            r->delta = i == 0 ? 3 : i == 1 ? -2 : 0;
            if (!STAGED && r->delta) {
                r->output = r->input;
            } else if (!REUSE || batch == 0) {
                r->output = calloc(N, sizeof *cells);
                if (!r->output) return 1;
            }
        }
        rendezvous();
        rendezvous();
        if (STAGED) {
            for (int i = 0; i < 2; ++i)
                memcpy(jobs[i].input, jobs[i].output, N * sizeof *cells);
        }
        int32_t *u = jobs[2].output, *v = jobs[3].output;
        printf("%d %d %d %d %d %d\n", cells[dst], cells[dst + 2 * N - 1],
               u[N / 2 - 1], u[N - 1], v[N / 2 - 1], v[N - 1]);
        if (!REUSE || batch == BATCHES - 1) {
            for (int i = 0; i < LANES; ++i)
                if (STAGED || !jobs[i].delta) free(jobs[i].output);
        }
    }
    for (int i = 0; i < LANES; ++i) check(pthread_join(threads[i], NULL));
    check(pthread_barrier_destroy(&phase));
    free(cells);
    return 0;
}
