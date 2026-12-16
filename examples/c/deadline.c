#include "threads.h"

static int64_t adjust(int x) { return 2LL * x + 1; }

int main(void) {
    Job jobs[2];
    deadline = now(CLOCK_MONOTONIC);
    deadline.tv_sec += 60;
    for (int k = 0; k < 2; ++k) {
        allocate(&jobs[k], 8192, k ? adjust : NULL);
        for (int i = 0; i < jobs[k].count; ++i)
            jobs[k].cells[i] = (19 * i + 7) % 31;
        launch(&jobs[k]);
    }
    int total = 0, digest = 0;
    for (int k = 0; k < 2; ++k) {
        Job *job = &jobs[k];
        wait_then_join(job, 1);
        for (int i = 0; i < job->count; ++i) {
            total += job->cells[i];
            digest = (31 * digest + job->cells[i]) % 1000003;
        }
        free(job->cells);
    }
    check_deadline();
    printf("%d %d\n", total, digest);
}
