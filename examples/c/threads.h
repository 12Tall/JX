#ifndef JX_BENCH_THREADS_H
#define JX_BENCH_THREADS_H

// Standalone Linux benchmarks: each row belongs to one thread until join.
#define _GNU_SOURCE
#include <errno.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>

typedef int64_t (*Transform)(int);
typedef struct {
    pthread_t thread;
    int *cells;
    int count;
    Transform transform; // NULL selects inclusive prefix sum.
} Job;

static inline void check(int error) {
    if (error) {
        fprintf(stderr, "thread or clock failure: %d\n", error);
        exit(1);
    }
}

static inline struct timespec now(clockid_t clock) {
    struct timespec t;
    check(clock_gettime(clock, &t));
    return t;
}

// Set once before creating any worker and never modified while they run.
static struct timespec deadline;
static inline void check_deadline(void) {
    struct timespec t = now(CLOCK_MONOTONIC);
    if (t.tv_sec > deadline.tv_sec ||
        (t.tv_sec == deadline.tv_sec && t.tv_nsec >= deadline.tv_nsec))
        check(ETIMEDOUT);
}

static inline void allocate(Job *job, int count, Transform transform) {
    job->cells = calloc(count, sizeof *job->cells);
    if (!job->cells) exit(1);
    job->count = count;
    job->transform = transform;
}

static inline void *compute(void *arg) {
    Job *job = arg;
    int64_t sum = 0;
    for (int i = 0; i < job->count; ++i) {
        if (deadline.tv_sec && i % 256 == 0) check_deadline();
        int x = job->cells[i];
        int64_t value = job->transform ? job->transform(x) : (sum += x);
        if (value < INT32_MIN || value > INT32_MAX) exit(1);
        job->cells[i] = (int)value;
    }
    return NULL;
}

static inline void launch(Job *job) {
    check(pthread_create(&job->thread, NULL, compute, job));
}

static inline void join(Job *job) {
    check(pthread_join(job->thread, NULL));
}

static inline void wait_then_join(Job *job, int seconds) {
    struct timespec until = now(CLOCK_REALTIME);
    until.tv_sec += seconds;
    int result = pthread_timedjoin_np(job->thread, NULL, &until);
    if (result == ETIMEDOUT) join(job);
    else check(result);
}
#endif
