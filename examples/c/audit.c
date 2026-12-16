#include "plan.h"

static int64_t score(int x) { return x < 0 ? 0 : 2LL * x + 1; }

int main(void) {
    deadline = now(CLOCK_MONOTONIC);
    deadline.tv_sec += 60;
    for (int k = 0; k < 4; ++k) {
        allocate(&jobs[k], 4096, score);
        for (int i = 0; i < jobs[k].count; ++i)
            jobs[k].cells[i] = (i + k * 11) % 61 - 9;
    }
    run_plan();
    wait_then_join(&jobs[D], 30);
    for (int k = 0; k < 4; ++k) {
        if (k != D) join(&jobs[k]);
        // Hand the same storage to a new scan thread only after the map exits.
        jobs[k].transform = NULL;
        launch(&jobs[k]);
    }
    int total = 0, digest = 0;
    for (int k = 0; k < 4; ++k) {
        Job *job = &jobs[k];
        join(job);
        total += job->cells[job->count - 1];
        for (int i = 0; i < job->count; ++i)
            digest = (31 * digest + job->cells[i]) % 1000003;
        free(job->cells);
    }
    check_deadline();
    printf("%d %d\n", total, digest);
}
