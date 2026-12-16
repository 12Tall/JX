#ifndef JX_BENCH_PLAN_H
#define JX_BENCH_PLAN_H
#include "threads.h"
#include <stdbool.h>

// A single four-way batch per process. C is the independent exit from A/B.
enum { A, B, C, D };
static Job jobs[4];
static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t changed = PTHREAD_COND_INITIALIZER;
static bool started, done[4];

static bool ready(int id) {
    switch (id) {
    case A: return done[B] || done[C];
    case B: return done[A];
    case C: return true;
    case D: return done[A] && done[B];
    default: abort();
    }
}

static void *planned(void *arg) {
    int id = (Job *)arg - jobs;
    check(pthread_mutex_lock(&lock));
    while (!started || !ready(id)) check(pthread_cond_wait(&changed, &lock));
    check(pthread_mutex_unlock(&lock));
    compute(arg);
    check(pthread_mutex_lock(&lock));
    done[id] = true;
    check(pthread_cond_broadcast(&changed));
    check(pthread_mutex_unlock(&lock));
    return NULL;
}

static void run_plan(void) {
    for (int k = 0; k < 4; ++k)
        check(pthread_create(&jobs[k].thread, NULL, planned, &jobs[k]));
    check(pthread_mutex_lock(&lock));
    started = true;
    check(pthread_cond_broadcast(&changed));
    check(pthread_mutex_unlock(&lock));
}
#endif
